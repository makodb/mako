//! Borrow the same BSON payload from either UTF-8 or byte-preserving values.
use bson::{Bson, Document, RawLegacy};

pub(crate) fn text(value: &Bson) -> Option<&[u8]> {
    match value {
        Bson::String(value) | Bson::Symbol(value) | Bson::JavaScriptCode(value) => {
            Some(value.as_bytes())
        }
        Bson::RawString(value) => Some(value),
        Bson::RawLegacy(value) => match value.as_ref() {
            RawLegacy::Symbol(value) | RawLegacy::JavaScriptCode(value) => Some(value),
            _ => None,
        },
        _ => None,
    }
}

pub(crate) fn regex(value: &Bson) -> Option<(&[u8], &[u8])> {
    match value {
        Bson::RegularExpression(value) => {
            Some((value.pattern.as_bytes(), value.options.as_bytes()))
        }
        Bson::RawLegacy(value) => match value.as_ref() {
            RawLegacy::RegularExpression { pattern, options } => Some((pattern, options)),
            _ => None,
        },
        _ => None,
    }
}

pub(crate) fn scope(value: &Bson) -> Option<(&[u8], &Document)> {
    match value {
        Bson::JavaScriptCodeWithScope(value) => Some((value.code.as_bytes(), &value.scope)),
        Bson::RawLegacy(value) => match value.as_ref() {
            RawLegacy::JavaScriptCodeWithScope { code, scope } => Some((code, scope)),
            _ => None,
        },
        _ => None,
    }
}

pub(crate) fn is_regex(value: &Bson) -> bool {
    value.element_type() == bson::spec::ElementType::RegularExpression
}
