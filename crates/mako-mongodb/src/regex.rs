//! MongoDB query regexes use PCRE2 in UTF mode, without Unicode character
//! classes unless the pattern enables them. Keep original flags for BSON regex
//! equality: duplicate and reordered flags affect equality with stored regexes.
use crate::error::{Error, Result};
use bson::{Bson, Document};
use pcre2::bytes::{Regex as Compiled, RegexBuilder};

pub(crate) struct Regex {
    compiled: Compiled,
    options: String,
}

impl Regex {
    pub fn extra_bytes(&self) -> usize {
        // The pinned two-byte PCRE2 link format caps compiled code at 64 KiB.
        // Include a conservative allowance for capture names, lookups and
        // cached match buffers beyond the source pattern's BSON byte count.
        65_536 + self.compiled.captures_len() * 256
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
        let mut pattern = "";
        let mut options = "";
        for (name, value) in document {
            match name.as_str() {
                "$regex" => match value {
                    Bson::String(value) => pattern = value,
                    Bson::RegularExpression(value) => {
                        if !value.options.is_empty() {
                            if !options.is_empty() {
                                return Err(Error::new(
                                    51074,
                                    "Location51074",
                                    "options set in both $regex and $options",
                                ));
                            }
                            options = &value.options;
                        }
                        pattern = &value.pattern;
                    }
                    _ => return Err(Error::bad_value("$regex has to be a string")),
                },
                "$options" => {
                    let Bson::String(value) = value else {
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
        Self::new(pattern, options)
    }

    pub fn matches(&self, value: &Bson) -> Result<bool> {
        let text = match value {
            Bson::String(text) | Bson::Symbol(text) => text,
            Bson::RegularExpression(value) => {
                return Ok(value.pattern == self.compiled.as_str() && value.options == self.options);
            }
            _ => return Ok(false),
        };
        // MongoDB treats PCRE2 match/depth-limit errors as nonmatches.
        let Ok(Some(captures)) = self.compiled.captures(text.as_bytes()) else {
            return Ok(false);
        };
        for index in 0..captures.len() {
            if let Some(group) = captures.get(index) {
                if !text.is_char_boundary(group.start()) || !text.is_char_boundary(group.end()) {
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
