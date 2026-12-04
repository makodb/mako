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
