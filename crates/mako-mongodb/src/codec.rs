//! Byte-preserving BSON codec, including regex option order and raw strings.
use crate::error::{Error, Result};
use bson::{Bson, Document};

#[path = "codec_raw.rs"]
mod raw;

#[cfg(test)]
#[path = "codec_raw_tests.rs"]
mod raw_tests;

#[cfg(test)]
#[path = "raw_field_name_tests.rs"]
mod field_name_tests;

pub(crate) fn decode(bytes: &[u8]) -> Result<Document> {
    raw::decode(bytes).map_err(Error::bad_value)
}

pub(crate) fn decode_fields(bytes: &[u8]) -> Result<Vec<(bson::FieldName, Bson)>> {
    raw::decode_fields(bytes).map_err(Error::bad_value)
}

pub(crate) fn encode(document: &Document) -> Result<Vec<u8>> {
    raw::encode(document).map_err(Error::bad_value)
}

pub(crate) fn encode_reply(document: &Document) -> Result<Vec<u8>> {
    raw::encode_reply(document).map_err(Error::bad_value)
}

pub(crate) fn encode_array(key: &str, values: &[Bson]) -> Result<Vec<u8>> {
    raw::encode_array(key, values).map_err(Error::bad_value)
}

pub(crate) fn value_size(value: &Bson) -> Result<usize> {
    raw::value_size(value).map_err(Error::bad_value)
}

pub(crate) fn reply_value_size(value: &Bson) -> Result<usize> {
    raw::reply_value_size(value).map_err(Error::bad_value)
}

pub(crate) fn write_column_literal(value: &Bson, out: &mut Vec<u8>) -> Result<()> {
    raw::column_literal(value, out).map_err(Error::bad_value)
}

/// A literal is a BSON element with an empty name. Reuse the checked
/// raw iterator for the first element only. The four bytes immediately
/// before it have already been consumed by the caller.
pub(crate) fn read_column_literal(remaining: &mut [u8]) -> Result<(Bson, usize)> {
    let invalid = || Error::bad_value("invalid BSON Column literal");
    let len = i32::try_from(remaining.len()).map_err(|_| invalid())?;
    remaining
        .get_mut(..4)
        .ok_or_else(invalid)?
        .copy_from_slice(&len.to_le_bytes());
    let raw = bson::RawDocument::from_bytes(remaining).map_err(|_| invalid())?;
    let first = raw
        .iter_elements()
        .next()
        .ok_or_else(invalid)?
        .map_err(|_| invalid())?;
    if !first.key_bytes().is_empty() {
        return Err(invalid());
    }
    let consumed = first.len() + 2;
    let value = raw::element_value(first, 0).map_err(Error::bad_value)?;
    Ok((value, consumed))
}

#[cfg(test)]
mod tests {
    #[test]
    fn serializer_errors_keep_key_details_without_embedding_full_bson_values() {
        use std::collections::BTreeMap;
        let error = bson::to_vec(&BTreeMap::from([(1, 2)])).unwrap_err();
        assert_eq!(error.to_string(), "Invalid map key type: 1");
        match error {
            bson::ser::Error::InvalidDocumentKey(value) => assert_eq!(*value, bson::Bson::Int32(1)),
            other => panic!("unexpected serializer error: {other}"),
        }
        assert!(std::mem::size_of::<bson::ser::Error>() < std::mem::size_of::<bson::Bson>());
    }

    #[test]
    fn duplicate_reply_fields_are_explicit_and_discarded_when_mutated() {
        let fields = vec![("a".into(), Bson::Int32(1)), ("a".into(), Bson::Int32(2))];
        let generated = Document::from_reply_fields(fields.clone());
        let expected = doc! {"a":2};
        assert_eq!(generated, expected);
        assert_eq!(encode(&generated).unwrap(), encode(&expected).unwrap());
        let reply = encode_reply(&generated).unwrap();
        assert_eq!(decode_fields(&reply).unwrap(), fields);
        let input = decode(&reply).unwrap();
        assert!(input.reply_fields().is_none());
        assert_eq!(encode_reply(&input).unwrap(), encode(&expected).unwrap());
        let mut copy = generated.clone();
        *copy.get_mut("a").unwrap() = Bson::Int32(3);
        assert!(copy.reply_fields().is_none());
        assert_eq!(encode_reply(&copy).unwrap(), encode(&doc! {"a":3}).unwrap());
        assert_eq!(encode_reply(&generated).unwrap(), reply);
    }

    #[test]
    fn duplicate_source_names_survive_clone_without_changing_value_equality() {
        let source = bson::Document::from_source_fields([
            (bson::FieldName::from("a"), bson::Bson::Int32(1)),
            (bson::FieldName::from("b"), bson::Bson::Int32(2)),
            (bson::FieldName::from("a"), bson::Bson::Int32(3)),
            (bson::FieldName::from("c"), bson::Bson::Int32(4)),
        ]);
        assert_eq!(source, bson::doc! {"a":3,"b":2,"c":4});
        let mut copy = source.clone();
        let names = copy
            .source_field_names()
            .unwrap()
            .iter()
            .map(|key| key.as_str().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(names, vec!["a", "b", "a", "c"]);
        copy.insert("a", 5);
        assert!(copy.source_field_names().is_none());
        assert_eq!(source.source_field_names().unwrap().len(), 4);
        assert_eq!(source.get_i32("a"), Ok(3));
    }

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
