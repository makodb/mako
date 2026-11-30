//! Preserve BSON regex option order across the BSON library's normalization.
//! Both decoding and encoding otherwise use the library's normal BSON codec.
use crate::error::{Error, Result};
use bson::{raw::RawBsonRef, Bson, Document, RawDocument};

fn invalid(error: impl std::fmt::Display) -> Error {
    Error::bad_value(error.to_string())
}

pub(crate) fn decode(bytes: &[u8]) -> Result<Document> {
    let mut document = bson::from_slice(bytes).map_err(invalid)?;
    restore(
        &mut document,
        RawDocument::from_bytes(bytes).map_err(invalid)?,
    )?;
    Ok(document)
}

fn restore(document: &mut Document, raw: &RawDocument) -> Result<()> {
    for element in raw {
        let (key, value) = element.map_err(invalid)?;
        let owned = document
            .get_mut(key)
            .ok_or_else(|| invalid("missing decoded field"))?;
        restore_value(owned, value)?;
    }
    Ok(())
}

fn restore_value(owned: &mut Bson, raw: RawBsonRef<'_>) -> Result<()> {
    match (owned, raw) {
        (Bson::RegularExpression(regex), RawBsonRef::RegularExpression(raw)) => {
            regex.options = raw.options.to_owned();
        }
        (Bson::Document(document), RawBsonRef::Document(raw)) => restore(document, raw)?,
        (Bson::Array(values), RawBsonRef::Array(raw)) => {
            for (value, raw) in values.iter_mut().zip(raw) {
                restore_value(value, raw.map_err(invalid)?)?;
            }
        }
        (Bson::JavaScriptCodeWithScope(value), RawBsonRef::JavaScriptCodeWithScope(raw)) => {
            restore(&mut value.scope, raw.scope)?;
        }
        _ => {}
    }
    Ok(())
}

pub(crate) fn encode(document: &Document) -> Result<Vec<u8>> {
    let mut bytes = bson::to_vec(document).map_err(invalid)?;
    // Sorting options changes neither their UTF-8 byte length nor BSON offsets.
    // Collect borrowed replacements while the encoded document is immutable,
    // then copy only the affected option strings. Nested documents are never
    // cloned or re-encoded separately.
    let mut patches = Vec::new();
    collect(
        &mut document.iter().map(|(_, value)| value),
        &bytes,
        0,
        &mut patches,
    )?;
    for (offset, options) in patches {
        bytes[offset..offset + options.len()].copy_from_slice(options.as_bytes());
    }
    Ok(bytes)
}

pub(crate) fn encode_array(key: &str, values: &[Bson]) -> Result<Vec<u8>> {
    let mut bytes =
        bson::to_vec(&std::collections::BTreeMap::from([(key, values)])).map_err(invalid)?;
    let start = 4 + 1 + key.len() + 1;
    let mut patches = Vec::new();
    collect(
        &mut values.iter(),
        &bytes[start..bytes.len() - 1],
        start,
        &mut patches,
    )?;
    for (offset, options) in patches {
        bytes[offset..offset + options.len()].copy_from_slice(options.as_bytes());
    }
    Ok(bytes)
}

fn collect<'a>(
    values: &mut dyn Iterator<Item = &'a Bson>,
    bytes: &[u8],
    base: usize,
    patches: &mut Vec<(usize, &'a str)>,
) -> Result<()> {
    let raw = RawDocument::from_bytes(bytes).map_err(invalid)?;
    let mut offset = 4;
    for (value, element) in values.zip(raw.iter_elements()) {
        let element = element.map_err(invalid)?;
        offset += 1 + element.key().len() + 1;
        let length = element.len();
        let body = &bytes[offset..offset + length];
        match value {
            Bson::RegularExpression(regex) => {
                let start = base + offset + regex.pattern.len() + 1;
                patches.push((start, &regex.options));
            }
            Bson::Document(document) => {
                collect(
                    &mut document.iter().map(|(_, value)| value),
                    body,
                    base + offset,
                    patches,
                )?;
            }
            Bson::Array(values) => collect(&mut values.iter(), body, base + offset, patches)?,
            Bson::JavaScriptCodeWithScope(value) => {
                let scope_offset = 4 + 4 + value.code.len() + 1;
                collect(
                    &mut value.scope.iter().map(|(_, value)| value),
                    &body[scope_offset..],
                    base + offset + scope_offset,
                    patches,
                )?;
            }
            _ => {}
        }
        offset += length;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use bson::{doc, JavaScriptCodeWithScope, Regex};

    #[test]
    fn regex_options_survive_documents_arrays_scopes_and_repeated_round_trips() {
        let regex = Bson::RegularExpression(Regex {
            pattern: "a".into(),
            options: "miim".into(),
        });
        let document = doc! {
            "value": regex.clone(),
            "nested": { "values": [regex.clone(), { "value": regex.clone() }] },
            "code": Bson::JavaScriptCodeWithScope(JavaScriptCodeWithScope {
                code: "λ".into(), scope: doc! { "value": regex }
            }),
        };
        let encoded = encode(&document).unwrap();
        assert_ne!(encoded, bson::to_vec(&document).unwrap());
        let decoded = decode(&encoded).unwrap();
        assert_eq!(decoded, document);
        assert_eq!(encode(&decoded).unwrap(), encoded);
    }
}
