//! MongoDB query regexes use PCRE2 in UTF mode, without Unicode character
//! classes unless the pattern enables them. Keep original flags for BSON regex
//! equality: duplicate and reordered flags affect equality with stored regexes.
use crate::error::{Error, Result};
use bson::{Bson, Document};
use pcre2::bytes::{Regex as Compiled, RegexBuilder};

#[derive(Clone)]
pub(crate) struct Regex {
    compiled: Compiled,
    options: String,
}

impl Regex {
    pub fn diagnostic(&self, output: &mut Vec<u8>) {
        output.push(b'/');
        output.extend_from_slice(self.compiled.as_str().as_bytes());
        output.push(b'/');
        output.extend_from_slice(self.options.as_bytes());
    }

    pub fn predicate_identity(&self) -> Vec<u8> {
        let pattern = self.compiled.as_str().as_bytes();
        let mut output = (pattern.len() as u64).to_le_bytes().to_vec();
        output.extend(pattern);
        output.extend(self.options.as_bytes());
        output
    }

    pub fn cache_flags(&self) -> Vec<u8> {
        b"imsx"
            .iter()
            .copied()
            .filter(|flag| self.options.as_bytes().contains(flag))
            .collect()
    }

    pub fn identifier_bounds(&self) -> Result<crate::index_bounds::Bounds> {
        use crate::index_bounds::{Bounds, Endpoint};
        let literal = Bson::RegularExpression(bson::Regex {
            pattern: self.compiled.as_str().to_owned(),
            options: self.options.clone(),
        });
        let prefix = index_prefix(self.compiled.as_str().as_bytes(), &self.options);
        let strings = if prefix.is_empty() {
            crate::query::bounds::type_bounds(15)
        } else {
            let lower = crate::ordered_key::string_boundary(&prefix);
            let mut successor = prefix;
            while successor.last() == Some(&255) {
                successor.pop();
            }
            let upper = if let Some(last) = successor.last_mut() {
                *last += 1;
                crate::ordered_key::string_boundary(&successor)
            } else {
                vec![18]
            };
            Bounds::range(Endpoint::new(lower, true), Endpoint::new(upper, false))
        };
        Ok(strings.union(Bounds::point(crate::ordered_key::encode(&literal)?)))
    }

    pub fn new(pattern: &str, options: &str) -> Result<Self> {
        let mut builder = RegexBuilder::new();
        builder.utf(true);
        for option in options.chars() {
            match option {
                'i' => {
                    builder.caseless(true);
                }
                'm' => {
                    builder.multi_line(true);
                }
                's' => {
                    builder.dotall(true);
                }
                'x' => {
                    builder.extended(true);
                }
                'u' => {}
                _ => return Err(Error::new(51108, "Location51108", "invalid regex option")),
            }
        }
        if pattern.contains('\0') {
            return Err(Error::bad_value(
                "regular expression cannot contain an embedded null byte",
            ));
        }
        let compiled = builder.build(pattern).map_err(|error| {
            Error::new(
                51091,
                "Location51091",
                format!("regular expression is invalid: {error}"),
            )
        })?;
        Ok(Self {
            compiled,
            options: options.to_owned(),
        })
    }

    pub fn parse(document: &Document) -> Result<Self> {
        let mut pattern: &[u8] = b"";
        let mut options: &[u8] = b"";
        for (name, value) in document {
            match name.as_str() {
                "$regex" => match value {
                    Bson::String(value) => pattern = value.as_bytes(),
                    Bson::RawString(value) => pattern = value,
                    Bson::RegularExpression(value) => {
                        if !value.options.is_empty() {
                            if !options.is_empty() {
                                return Err(Error::new(
                                    51074,
                                    "Location51074",
                                    "options set in both $regex and $options",
                                ));
                            }
                            options = value.options.as_bytes();
                        }
                        pattern = value.pattern.as_bytes();
                    }
                    _ => return Err(Error::bad_value("$regex has to be a string")),
                },
                "$options" => {
                    let Some(value) = value.as_string_bytes() else {
                        return Err(Error::bad_value("$options has to be a string"));
                    };
                    if !options.is_empty() {
                        return Err(Error::new(
                            51075,
                            "Location51075",
                            "options set in both $regex and $options",
                        ));
                    }
                    options = value;
                }
                _ => {}
            }
        }
        // Option validation precedes pattern compilation, including malformed
        // string bytes. Keep parser type errors ahead of both checks.
        if options.iter().any(|byte| !b"imsxu".contains(byte)) {
            return Err(Error::new(51108, "Location51108", "invalid regex option"));
        }
        if pattern.contains(&0) {
            return Err(Error::bad_value(
                "regular expression cannot contain an embedded null byte",
            ));
        }
        let pattern = std::str::from_utf8(pattern).map_err(|_| {
            Error::new(
                51091,
                "Location51091",
                "regular expression is not valid UTF-8",
            )
        })?;
        Self::new(
            pattern,
            std::str::from_utf8(options).expect("validated ASCII options"),
        )
    }

    pub fn matches(&self, value: &Bson) -> Result<bool> {
        let text = match value {
            Bson::String(text) | Bson::Symbol(text) => text.as_bytes(),
            Bson::RawString(text) => text,
            Bson::RegularExpression(value) => {
                return Ok(value.pattern == self.compiled.as_str() && value.options == self.options);
            }
            _ => return Ok(false),
        };
        // MongoDB treats PCRE2 match/depth-limit errors as nonmatches.
        let Ok(Some(captures)) = self.compiled.captures(text) else {
            return Ok(false);
        };
        for index in 0..captures.len() {
            if let Some(group) = captures.get(index) {
                let boundary = |index| text.get(index).is_none_or(|byte| byte & 0xc0 != 0x80);
                if !boundary(group.start()) || !boundary(group.end()) {
                    return Err(Error::new(
                        12407700,
                        "Location12407700",
                        "regex match boundary falls inside a UTF-8 character",
                    ));
                }
            }
        }
        Ok(true)
    }
}

/// The 8.0 prefix analysis operates on bytes, including optional trailing UTF-8
/// bytes. Keep those index candidates separate from PCRE2 match evaluation.
fn index_prefix(pattern: &[u8], options: &str) -> Vec<u8> {
    let (mut tail, absolute) = if let Some(tail) = pattern.strip_prefix(b"\\A") {
        (tail, true)
    } else if let Some(tail) = pattern.strip_prefix(b"^") {
        (tail, false)
    } else {
        return Vec::new();
    };
    if options
        .bytes()
        .any(|flag| !matches!(flag, b's' | b'x') && !(flag == b'm' && absolute))
        || tail.iter().enumerate().any(|(i, byte)| {
            *byte == b'|' && (i == 0 || tail[i - 1] != b'\\' || i >= 2 && tail[i - 2] == b'\\')
        })
    {
        return Vec::new();
    }
    let extended = options.contains('x');
    let mut prefix = Vec::new();
    while let Some((&byte, rest)) = tail.split_first() {
        tail = rest;
        match byte {
            b'*' | b'?' => {
                prefix.pop();
                break;
            }
            b'\\' => {
                let Some((&escaped, rest)) = tail.split_first() else {
                    break;
                };
                tail = rest;
                if escaped == b'Q' {
                    while !tail.is_empty() {
                        if let Some(rest) = tail.strip_prefix(b"\\E") {
                            tail = rest;
                            break;
                        }
                        prefix.push(tail[0]);
                        tail = &tail[1..];
                    }
                } else if escaped.is_ascii_alphanumeric() {
                    break;
                } else {
                    prefix.push(escaped);
                }
            }
            b'^' | b'$' | b'.' | b'[' | b'(' | b')' | b'+' | b'{' => break,
            b'#' if extended => break,
            byte if extended && b" \t\n\r\x0b\x0c".contains(&byte) => (),
            byte => prefix.push(byte),
        }
    }
    prefix
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pinned_engine_preserves_syntax_and_utf8_boundaries() {
        assert!(Regex::new("(?<=a{1,3})b", "").is_err());
        assert_eq!(
            Regex::new("(\\C)\\C", "")
                .unwrap()
                .matches(&Bson::String("é".into()))
                .unwrap_err()
                .code,
            12407700
        );
        assert!(Regex::new("\\C\\C", "")
            .unwrap()
            .matches(&Bson::String("é".into()))
            .unwrap());
    }
}
