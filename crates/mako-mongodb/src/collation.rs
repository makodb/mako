//! Validation for an explicit simple binary collation specification.
use crate::error::{Error, Result};
use bson::{Bson, Document};

/// Find requires an object even for an explicit null. The aggregation IDL
/// treats null and undefined as an omitted optional object. Validate the
/// object's contents only after the remaining command envelope is parsed.
pub(crate) fn read_option(value: Option<&Bson>, find: bool) -> Result<Option<&Document>> {
    match value {
        None => Ok(None),
        Some(Bson::Document(spec)) => Ok(Some(spec)),
        Some(Bson::Null | Bson::Undefined) if !find => Ok(None),
        _ => Err(Error::new(
            14,
            "TypeMismatch",
            if find {
                "Expected field collationto be of type object"
            } else {
                "collation must be an object"
            },
        )),
    }
}

fn type_error(field: &(impl AsRef<[u8]> + std::fmt::Display + ?Sized)) -> Error {
    Error::new(
        14,
        "TypeMismatch",
        format!("invalid type for collation.{field}"),
    )
}

pub(crate) fn binary(document: &Document) -> Result<()> {
    let mut locale = None;
    for (field, value) in document {
        // IDL fields treat null and undefined as absent, except optionalBool.
        let absent = matches!(value, Bson::Null | Bson::Undefined);
        match field.as_str() {
            Some("locale") | Some("version") => {
                if absent {
                    continue;
                }
                let Bson::String(value) = value else {
                    return Err(Error::new(14, "TypeMismatch", format!(
                        "BSON field 'collation.{field}' is the wrong type '{}', expected type 'string'",
                        crate::command::bson_type_name(value)
                    )));
                };
                if field == "locale" {
                    locale = Some(value.as_str());
                }
            }
            Some("caseLevel") | Some("numericOrdering") | Some("normalization") => {
                if !absent && !matches!(value, Bson::Boolean(_)) {
                    return Err(type_error(field));
                }
            }
            Some("backwards") => {
                if !matches!(value, Bson::Boolean(_)) {
                    return Err(type_error(field));
                }
            }
            Some("strength") => {
                if absent {
                    continue;
                }
                let strength = crate::key::numeric_i32(value)?.ok_or_else(|| type_error(field))?;
                if !(0..=5).contains(&strength) {
                    return Err(Error::bad_value("collation strength must be in [0, 5]"));
                }
            }
            Some("caseFirst") | Some("alternate") | Some("maxVariable") => {
                if absent {
                    continue;
                }
                let Bson::String(value) = value else {
                    return Err(type_error(field));
                };
                let valid = match field.as_str() {
                    Some("caseFirst") => matches!(value.as_str(), "upper" | "lower" | "off"),
                    Some("alternate") => matches!(value.as_str(), "non-ignorable" | "shifted"),
                    _ => matches!(value.as_str(), "punct" | "space"),
                };
                if !valid {
                    return Err(Error::bad_value(format!("invalid collation.{field}")));
                }
            }
            _ => return Err(crate::ddl_request::unknown("collation", field)),
        }
    }
    let locale = locale.ok_or_else(|| {
        Error::new(
            40414,
            "IDLFailedToParse",
            "BSON field 'collation.locale' is missing but a required field",
        )
    })?;
    validate_locale(document, locale)?;
    if locale != "simple" {
        return Err(Error::unsupported(
            "nonbinary collations are not implemented",
        ));
    }
    Ok(())
}

// Locale names accepted by the 8.0 ICU collation catalog. Invalid locales
// are a BadValue even on commands with empty input. ICU supplies a fallback
// name for regional spellings that do not have separate collation rules.
const LOCALES: &[&str] = &[
    "af",
    "am",
    "ar",
    "as",
    "az",
    "be",
    "bg",
    "bn",
    "bo",
    "bs",
    "bs_Cyrl",
    "ca",
    "chr",
    "cs",
    "cy",
    "da",
    "de",
    "de_AT",
    "dsb",
    "dz",
    "ee",
    "el",
    "en",
    "en_US",
    "en_US_POSIX",
    "eo",
    "es",
    "et",
    "fa",
    "fa_AF",
    "fi",
    "fil",
    "fo",
    "fr",
    "fr_CA",
    "ga",
    "gl",
    "gu",
    "ha",
    "haw",
    "he",
    "hi",
    "hr",
    "hsb",
    "hu",
    "hy",
    "id",
    "ig",
    "is",
    "it",
    "ja",
    "ka",
    "kk",
    "kl",
    "km",
    "kn",
    "ko",
    "kok",
    "ky",
    "lb",
    "lkt",
    "ln",
    "lo",
    "lt",
    "lv",
    "mk",
    "ml",
    "mn",
    "mr",
    "ms",
    "mt",
    "my",
    "nb",
    "ne",
    "nl",
    "nn",
    "om",
    "or",
    "pa",
    "pl",
    "ps",
    "pt",
    "ro",
    "ru",
    "se",
    "si",
    "sk",
    "sl",
    "smn",
    "sq",
    "sr",
    "sr_Latn",
    "sv",
    "sw",
    "ta",
    "te",
    "th",
    "to",
    "tr",
    "ug",
    "uk",
    "ur",
    "vi",
    "wae",
    "yi",
    "yo",
    "zh",
    "zh_Hant",
    "zu",
];

fn validate_locale(spec: &Document, locale: &str) -> Result<()> {
    if locale == "simple" || LOCALES.binary_search(&locale).is_ok() {
        return Ok(());
    }
    // Leave variant matching to the collation implementation.
    if locale.contains('@') {
        return Ok(());
    }
    let mut message = if locale.is_empty() {
        b"Field 'locale' cannot be the empty string in: ".to_vec()
    } else {
        b"Field 'locale' is invalid in: ".to_vec()
    };
    crate::bson_diagnostic::document(&mut message, spec)?;
    if locale.len() < 256 && locale.is_ascii() {
        let normalized = locale.replace('-', "_");
        let mut name = normalized.as_str();
        loop {
            if let Some(found) = LOCALES.iter().find(|code| code.eq_ignore_ascii_case(name)) {
                message.extend_from_slice(format!(". Did you mean '{found}'?").as_bytes());
                break;
            }
            let Some((shorter, _)) = name.rsplit_once('_') else {
                break;
            };
            name = shorter;
        }
    }
    Err(Error::from_bytes(2, "BadValue", message))
}
