use super::{decode, encode};
use bson::{
    doc,
    spec::{BinarySubtype, ElementType},
    Binary, Bson, DateTime, Decimal128, Document, JavaScriptCodeWithScope, Regex, Timestamp,
};
use std::str::FromStr;

#[test]
fn reference_bson_preserves_raw_generated_and_stored_strings() {
    let mut count = 0;
    for line in include_str!("../tests/fixtures/raw_strings_bson.tsv").lines() {
        let bytes: Vec<u8> = line
            .as_bytes()
            .chunks_exact(2)
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect();
        let decoded = decode(&bytes).unwrap();
        assert_eq!(encode(&decoded).unwrap(), bytes, "fixture {}", count + 1);
        count += 1;
    }
    assert_eq!(count, 3341);
}

#[test]
fn all_single_bytes_survive_nested_documents_arrays_and_scopes() {
    for byte in 0..=255 {
        let value = Bson::from_string_bytes(vec![b'a', 0, byte, b'z']);
        let document = doc! {
            "direct": value.clone(),
            "array": [value.clone(), {"nested": value.clone()}],
            "scope": Bson::JavaScriptCodeWithScope(JavaScriptCodeWithScope {
                code: "λ".into(), scope: doc! { "value": value.clone() }
            }),
            "regex": Bson::RegularExpression(Regex { pattern: "λ".into(), options: "miim".into() }),
        };
        let bytes = encode(&document).unwrap();
        let recovered = decode(&bytes).unwrap();
        assert_eq!(recovered, document);
        assert_eq!(encode(&recovered).unwrap(), bytes);
        assert_eq!(
            recovered.get("direct").unwrap().as_string_bytes(),
            Some([b'a', 0, byte, b'z'].as_slice())
        );
    }
}

#[test]
fn valid_utf8_normalizes_and_invalid_sequences_remain_bytes() {
    for bytes in [
        vec![],
        "é😀".as_bytes().to_vec(),
        vec![0],
        vec![0xc0, 0x80],
        vec![0xed, 0xa0, 0x80],
        vec![0xff],
        vec![0xe2, 0x82],
    ] {
        let value = Bson::from_string_bytes(bytes.clone());
        assert_eq!(
            matches!(value, Bson::String(_)),
            std::str::from_utf8(&bytes).is_ok()
        );
        assert_eq!(value.element_type(), ElementType::String);
        let roundtrip = decode(&encode(&doc! { "v": value }).unwrap()).unwrap();
        assert_eq!(
            roundtrip.get("v").unwrap().as_string_bytes(),
            Some(bytes.as_slice())
        );
    }
}

#[test]
fn ordinary_scalar_types_keep_standard_wire_bytes() {
    let mut document = doc! {
        "double": -0.0, "int": -4, "long": i64::MAX, "string": "a\0λ",
        "bool": true, "null": Bson::Null, "undefined": Bson::Undefined,
        "min": Bson::MinKey, "max": Bson::MaxKey,
        "date": DateTime::from_millis(-123),
        "oid": bson::oid::ObjectId::from_bytes([17; 12]),
        "decimal": Decimal128::from_str("1.00").unwrap(),
        "stamp": Timestamp { time: 77, increment: 9 },
        "code": Bson::JavaScriptCode("return 1".into()), "symbol": Bson::Symbol("λ".into()),
        "nested": { "array": [1, "two", {"three": true}] },
    };
    for subtype in 0..=255 {
        document.insert(
            format!("binary{subtype}"),
            Binary {
                subtype: BinarySubtype::from(subtype),
                bytes: vec![0, 128, 255],
            },
        );
    }
    let standard = bson::to_vec(&document).unwrap();
    assert_eq!(encode(&document).unwrap(), standard);
    assert_eq!(decode(&standard).unwrap(), document);
}

#[test]
fn malformed_structure_is_rejected_without_losing_raw_text() {
    let good = encode(&doc! { "v": Bson::RawString(vec![0xff, 0]) }).unwrap();
    for len in 0..good.len() {
        assert!(decode(&good[..len]).is_err());
    }
    for length in [i32::MIN, -1, 0, 1, 2, 4, i32::MAX] {
        let mut bad = good.clone();
        bad[7..11].copy_from_slice(&length.to_le_bytes());
        assert!(decode(&bad).is_err(), "{length}");
    }
    let mut bad = good;
    let end = bad.len();
    bad[end - 2] = 1;
    assert!(decode(&bad).is_err());
    assert!(encode(&doc! { "bad\0key": 1 }).is_err());
}

#[test]
fn serde_cannot_silently_change_a_raw_string_into_another_type() {
    let document = doc! { "raw": Bson::RawString(vec![0xff]) };
    assert!(bson::to_vec(&document).is_err());
    assert!(bson::from_bson::<Document>(Bson::Document(document)).is_err());
}
