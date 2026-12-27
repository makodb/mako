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
    pub fn bson(&self) -> bson::Regex {
        bson::Regex {
            pattern: self.compiled.as_str().to_owned(),
            options: self.options.clone(),
        }
    }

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

    pub(crate) fn exact_prefix(&self) -> bool {
        crate::collation::simple()
            && index_prefix(self.compiled.as_str().as_bytes(), &self.options).1
    }

    /// String limits shared by index bounds and their BSON description.
    pub(crate) fn index_strings(&self) -> Vec<Vec<u8>> {
        // Regex matching uses original bytes. ICU keys do not retain a
        // literal prefix, even for a case-sensitive locale.
        if !crate::collation::simple() {
            return vec![Vec::new()];
        }
        let (prefix, _) = index_prefix(self.compiled.as_str().as_bytes(), &self.options);
        let mut successor = prefix.clone();
        while successor.last() == Some(&255) {
            successor.pop();
        }
        if let Some(last) = successor.last_mut() {
            *last += 1;
            vec![prefix, successor]
        } else {
            vec![prefix]
        }
    }

    pub fn identifier_bounds(&self) -> Result<crate::index_bounds::Bounds> {
        use crate::index_bounds::{Bounds, Endpoint};
        let literal = Bson::RegularExpression(self.bson());
        let interval = self.index_strings();
        let strings = if interval[0].is_empty() {
            crate::query::bounds::type_bounds(15)
        } else {
            let lower = crate::ordered_key::string_boundary(&interval[0]);
            let upper = interval.get(1).map_or_else(
                || vec![18],
                |bytes| crate::ordered_key::string_boundary(bytes),
            );
            Bounds::range(Endpoint::new(lower, true), Endpoint::new(upper, false))
        };
        Ok(strings.union(Bounds::point(crate::ordered_key::encode(&literal)?)))
    }

    pub fn new(pattern: &str, options: &str) -> Result<Self> {
        validate_options(options.as_bytes())?;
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
                _ => unreachable!("validated ASCII regex options"),
            }
        }
        if pattern.contains('\0') {
            return Err(Error::bad_value(
                "regular expression cannot contain an embedded null byte",
            ));
        }
        let compiled = builder.build(pattern).map_err(compile_error)?;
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
                Some("$regex") => match value {
                    Bson::String(value) => pattern = value.as_bytes(),
                    Bson::RawString(value) => pattern = value,
                    value if crate::legacy_value::is_regex(value) => {
                        let (regex_pattern, regex_options) =
                            crate::legacy_value::regex(value).unwrap();
                        if !regex_options.is_empty() {
                            if !options.is_empty() {
                                return Err(Error::new(
                                    51074,
                                    "Location51074",
                                    "options set in both $regex and $options",
                                ));
                            }
                            options = regex_options;
                        }
                        pattern = regex_pattern;
                    }
                    _ => return Err(Error::bad_value("$regex has to be a string")),
                },
                Some("$options") => {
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
        validate_options(options)?;
        if pattern.contains(&0) {
            return Err(Error::bad_value(
                "regular expression cannot contain an embedded null byte",
            ));
        }
        let pattern = std::str::from_utf8(pattern).map_err(|_| invalid_utf8(pattern))?;
        Self::new(
            pattern,
            std::str::from_utf8(options).expect("validated ASCII options"),
        )
    }

    pub fn matches(&self, value: &Bson) -> Result<bool> {
        if let Some((pattern, options)) = crate::legacy_value::regex(value) {
            return Ok(
                pattern == self.compiled.as_str().as_bytes() && options == self.options.as_bytes()
            );
        }
        let text = match value {
            Bson::String(text) | Bson::Symbol(text) => text.as_bytes(),
            Bson::RawString(text) => text,
            Bson::RawLegacy(value) if matches!(value.as_ref(), bson::RawLegacy::Symbol(_)) => {
                let bson::RawLegacy::Symbol(text) = value.as_ref() else {
                    unreachable!()
                };
                text
            }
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

fn validate_options(options: &[u8]) -> Result<()> {
    if let Some(byte) = options.iter().find(|byte| !b"imsxu".contains(byte)) {
        let mut message = b" invalid flag in regex options: ".to_vec();
        message.push(*byte);
        return Err(Error::from_bytes(51108, "Location51108", message));
    }
    Ok(())
}

fn compile_error(error: pcre2::Error) -> Error {
    Error::new(
        51091,
        "Location51091",
        format!("Regular expression is invalid: {}", compile_message(error)),
    )
}

pub(crate) fn compile_message(error: pcre2::Error) -> String {
    let text = error.to_string();
    let message = text
        .strip_prefix("PCRE2: error matching: ")
        .or_else(|| text.strip_prefix("PCRE2: error compiling pattern: "))
        .or_else(|| {
            text.strip_prefix("PCRE2: error compiling pattern at offset ")
                .and_then(|tail| tail.split_once(": ").map(|(_, text)| text))
        })
        .unwrap_or(&text);
    message.to_owned()
}

fn invalid_utf8(pattern: &[u8]) -> Error {
    Error::new(
        51091,
        "Location51091",
        format!(
            "Regular expression is invalid: {}",
            invalid_utf8_message(pattern)
        ),
    )
}

pub(crate) fn invalid_utf8_message(pattern: &[u8]) -> String {
    // Compilation and matching use PCRE2's same UTF-8 validator. Matching an
    // empty UTF pattern obtains its precise error through the safe byte API;
    // no invalid Rust string or unchecked native call is constructed.
    static VALIDATOR: std::sync::OnceLock<Compiled> = std::sync::OnceLock::new();
    let validator = VALIDATOR.get_or_init(|| {
        RegexBuilder::new()
            .utf(true)
            .build("")
            .expect("empty UTF pattern")
    });
    validator
        .is_match(pattern)
        .err()
        .map(compile_message)
        .unwrap_or_else(|| "invalid UTF-8".into())
}

/// The 8.0 prefix analysis operates on bytes, including optional trailing UTF-8
/// bytes. Keep those index candidates separate from PCRE2 match evaluation.
fn index_prefix(pattern: &[u8], options: &str) -> (Vec<u8>, bool) {
    let (mut tail, absolute) = if let Some(tail) = pattern.strip_prefix(b"\\A") {
        (tail, true)
    } else if let Some(tail) = pattern.strip_prefix(b"^") {
        (tail, false)
    } else {
        return (Vec::new(), false);
    };
    if options
        .bytes()
        .any(|flag| !matches!(flag, b's' | b'x') && !(flag == b'm' && absolute))
        || tail.iter().enumerate().any(|(i, byte)| {
            *byte == b'|' && (i == 0 || tail[i - 1] != b'\\' || i >= 2 && tail[i - 2] == b'\\')
        })
    {
        return (Vec::new(), false);
    }
    let extended = options.contains('x');
    let mut prefix = Vec::new();
    while let Some((&byte, rest)) = tail.split_first() {
        tail = rest;
        match byte {
            b'*' | b'?' => {
                prefix.pop();
                return (prefix, false);
            }
            b'\\' => {
                let Some((&escaped, rest)) = tail.split_first() else {
                    return (prefix, false);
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
                    return (prefix, false);
                } else {
                    prefix.push(escaped);
                }
            }
            b'.' if tail == b"*" => break,
            b'^' | b'$' | b'.' | b'[' | b'(' | b')' | b'+' | b'{' => return (prefix, false),
            b'#' if extended => return (prefix, false),
            byte if extended && b" \t\n\r\x0b\x0c".contains(&byte) => (),
            byte => prefix.push(byte),
        }
    }
    let exact = !prefix.is_empty();
    (prefix, exact)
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
