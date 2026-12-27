//! Prefix-free simple-collation BSON keys. Lexicographic byte order agrees with
//! BSON comparison, including numeric equality across all four numeric types.
use crate::error::{Error, Result};
use bson::{Bson, Document};

#[path = "ordered_key_parse.rs"]
mod parse;
pub(crate) use parse::checked_component_len;
pub(crate) use parse::component_len;
pub(crate) use parse::validate_decoded_depth;

pub(crate) fn encode(value: &Bson) -> Result<Vec<u8>> {
    let mut output = Vec::new();
    append(value, &mut output)?;
    Ok(output)
}

/// Geographic index endpoints are generated cells, so they do not
/// occur among the predicate literals. Their original types are known.
/// Recover the signed S2 integer without a floating-point conversion.
pub(crate) fn cell_value(key: &[u8]) -> Option<Bson> {
    let value = match key {
        [17, prefix @ .., 0, 0] => Bson::String(std::str::from_utf8(prefix).ok()?.to_owned()),
        [_, 0, 0, 0, 8, 128, bytes @ ..] if bytes.len() == 8 => Bson::Binary(bson::Binary {
            subtype: 128u8.into(),
            bytes: bytes.to_vec(),
        }),
        [_, 3] => Bson::Int64(0),
        [_, sign @ (2 | 4), payload @ ..] if (6..=24).contains(&payload.len()) => {
            let mask = if *sign == 2 { 0xff } else { 0 };
            let mut exponent = [0; 4];
            for (a, b) in exponent.iter_mut().zip(payload) {
                *a = *b ^ mask;
            }
            let digits = &payload[4..payload.len() - 1];
            let places = u32::from_be_bytes(exponent) ^ (1 << 31);
            let power = places.checked_sub(digits.len() as u32)?;
            let mut magnitude = 0i128;
            for b in digits {
                let digit = (b ^ mask).checked_sub(b'0')?;
                if digit > 9 {
                    return None;
                }
                magnitude = magnitude * 10 + i128::from(digit);
            }
            magnitude = magnitude.checked_mul(10i128.checked_pow(power)?)?;
            let signed = if *sign == 2 { -magnitude } else { magnitude };
            Bson::Int64(signed.try_into().ok()?)
        }
        _ => return None,
    };
    (encode(&value).ok()? == key).then_some(value)
}

/// Index bounds may end inside a UTF-8 sequence, unlike stored BSON strings.
pub(crate) fn string_boundary(bytes: &[u8]) -> Vec<u8> {
    let mut key = vec![17];
    string(bytes, &mut key);
    key
}

pub(crate) fn array_component(key: &[u8], descending: bool) -> bool {
    let mask = if descending { 255 } else { 0 };
    key.first()
        .is_some_and(|byte| byte ^ mask == tag(&Bson::Array(Vec::new())))
}

fn tag(value: &Bson) -> u8 {
    // Zero terminates a container and cannot begin a value.
    (crate::compare::rank(value) + 2) as u8
}

fn append(value: &Bson, output: &mut Vec<u8>) -> Result<()> {
    output.push(tag(value));
    payload(value, output)
}

fn string(value: &[u8], output: &mut Vec<u8>) {
    for byte in value {
        output.push(*byte);
        if *byte == 0 {
            output.push(255);
        }
    }
    output.extend([0, 0]);
}

fn document(value: &Document, output: &mut Vec<u8>) -> Result<()> {
    for (name, value) in value {
        // Object comparison considers the value's type before the field name.
        output.push(tag(value));
        string(name.as_bytes(), output);
        payload(value, output)?;
    }
    output.push(0);
    Ok(())
}

fn payload(value: &Bson, output: &mut Vec<u8>) -> Result<()> {
    match value {
        Bson::MinKey | Bson::Undefined | Bson::Null | Bson::MaxKey => (),
        Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_) | Bson::Decimal128(_) => {
            crate::key::ordered_number(value, output)?;
        }
        Bson::String(value) | Bson::Symbol(value) | Bson::JavaScriptCode(value) => {
            string(value.as_bytes(), output);
        }
        Bson::RawString(value) => string(value, output),
        Bson::RawLegacy(value) => match value.as_ref() {
            bson::RawLegacy::Symbol(value) | bson::RawLegacy::JavaScriptCode(value) => {
                string(value, output)
            }
            bson::RawLegacy::RegularExpression { pattern, options } => {
                string(pattern, output);
                string(options, output);
            }
            bson::RawLegacy::JavaScriptCodeWithScope { code, scope } => {
                string(code, output);
                document(scope, output)?;
            }
            bson::RawLegacy::DbPointer { namespace, id } => {
                output.extend(((namespace.len() + 1) as u32).to_be_bytes());
                output.extend(namespace);
                output.push(0);
                output.extend(id.bytes());
            }
            bson::RawLegacy::BinaryOld(bytes) => {
                output.extend((bytes.len() as u32).to_be_bytes());
                output.push(2);
                output.extend(bytes);
            }
        },
        Bson::Document(value) => document(value, output)?,
        Bson::Array(values) => {
            for value in values {
                append(value, output)?;
            }
            output.push(0);
        }
        Bson::Binary(value) => {
            let subtype = u8::from(value.subtype);
            let length = value.bytes.len() + if subtype == 2 { 4 } else { 0 };
            output.extend((length as u32).to_be_bytes());
            output.push(subtype);
            if subtype == 2 {
                output.extend((value.bytes.len() as u32).to_le_bytes());
            }
            output.extend(&value.bytes);
        }
        Bson::ObjectId(value) => output.extend(value.bytes()),
        Bson::Boolean(value) => output.push(u8::from(*value)),
        Bson::DateTime(value) => {
            output.extend(((value.timestamp_millis() as u64) ^ (1 << 63)).to_be_bytes());
        }
        Bson::Timestamp(value) => {
            output.extend(value.time.to_be_bytes());
            output.extend(value.increment.to_be_bytes());
        }
        Bson::RegularExpression(value) => {
            string(value.pattern.as_bytes(), output);
            string(value.options.as_bytes(), output);
        }
        Bson::JavaScriptCodeWithScope(value) => {
            string(value.code.as_bytes(), output);
            document(&value.scope, output)?;
        }
        Bson::DbPointer(_) => {
            // The BSON crate keeps DbPointer fields private. Its wire payload
            // is a length-prefixed namespace and a twelve-byte ObjectId.
            let bytes = crate::codec::encode(&bson::doc! {"": value.clone()})?;
            let length = u32::from_le_bytes(
                bytes[6..10]
                    .try_into()
                    .map_err(|_| Error::new(1, "InternalError", "invalid DBPointer index key"))?,
            );
            output.extend(length.to_be_bytes());
            output.extend(&bytes[10..bytes.len() - 1]);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use bson::{
        doc, spec::BinarySubtype, Binary, DateTime, Decimal128, JavaScriptCodeWithScope, Regex,
        Timestamp,
    };

    fn pointer(name: &str) -> Bson {
        let mut bytes = vec![0, 0, 0, 0, 12, 0];
        bytes.extend(((name.len() + 1) as i32).to_le_bytes());
        bytes.extend(name.as_bytes());
        bytes.push(0);
        bytes.extend([3; 12]);
        bytes.push(0);
        let length = bytes.len() as i32;
        bytes[..4].copy_from_slice(&length.to_le_bytes());
        crate::codec::decode(&bytes).unwrap().remove("").unwrap()
    }

    #[test]
    fn exact_geographic_endpoints_round_trip() {
        for n in [
            i64::MIN,
            -3210000,
            -1,
            0,
            1,
            1000,
            360287970189639680,
            i64::MAX,
        ] {
            let value = Bson::Int64(n);
            assert_eq!(cell_value(&encode(&value).unwrap()), Some(value));
        }
        let value = Bson::Binary(bson::Binary {
            subtype: 128u8.into(),
            bytes: vec![0xff; 8],
        });
        assert_eq!(cell_value(&encode(&value).unwrap()), Some(value));
        assert_eq!(cell_value(&encode(&Bson::Double(0.1)).unwrap()), None);
    }

    #[test]
    fn byte_order_matches_bson_and_distinct_values_have_no_key_prefixes() {
        let mut values = vec![
            Bson::RawString(vec![0x80]),
            Bson::RawString(vec![0xff]),
            Bson::RawString(vec![b'a', 0, 0xff]),
            Bson::RawString(vec![0xc3, b'X', 0xa9]),
            Bson::MinKey,
            Bson::Undefined,
            Bson::Null,
            Bson::MaxKey,
            Bson::Boolean(false),
            Bson::Boolean(true),
            Bson::Document(doc! {}),
            Bson::Document(doc! {"z": 0}),
            Bson::Document(doc! {"a": ""}),
            Bson::Document(doc! {"a": 1, "b": 2}),
            Bson::Document(doc! {"b": 2, "a": 1}),
            Bson::Array(vec![]),
            Bson::Array(vec![0.into()]),
            Bson::Array(vec![1.into(), "x".into()]),
            Bson::ObjectId(bson::oid::ObjectId::from_bytes([0; 12])),
            Bson::ObjectId(bson::oid::ObjectId::from_bytes([255; 12])),
            Bson::Timestamp(Timestamp {
                time: 0,
                increment: u32::MAX,
            }),
            Bson::Timestamp(Timestamp {
                time: 1,
                increment: 0,
            }),
            pointer("a"),
            pointer("z"),
            pointer("aa"),
        ];
        for number in [
            i64::MIN,
            -9007199254740993,
            -1,
            0,
            1,
            9007199254740993,
            i64::MAX,
        ] {
            values.push(Bson::Int64(number));
            values.push(Bson::Decimal128(number.to_string().parse().unwrap()));
            values.push(Bson::Double(number as f64));
            values.push(Bson::DateTime(DateTime::from_millis(number)));
        }
        for number in [
            f64::NEG_INFINITY,
            -0.1,
            -f64::from_bits(1),
            -0.0,
            f64::from_bits(1),
            0.1,
            f64::MAX,
            f64::INFINITY,
            f64::NAN,
        ] {
            values.push(Bson::Double(number));
        }
        for number in [
            "-Infinity",
            "-1E6144",
            "-1E-6176",
            "-0E6111",
            "0.1",
            "1E-6176",
            "1.00",
            "1E6144",
            "Infinity",
            "NaN",
            "sNaN",
        ] {
            values.push(Bson::Decimal128(number.parse::<Decimal128>().unwrap()));
        }
        for string in ["", "\0", "\0\0", "\0x", "a", "a\0", "a\0b", "aa", "é"] {
            values.push(Bson::String(string.into()));
            values.push(Bson::Symbol(string.into()));
            values.push(Bson::JavaScriptCode(string.into()));
            values.push(Bson::JavaScriptCodeWithScope(JavaScriptCodeWithScope {
                code: string.into(),
                scope: doc! {"a": 1},
            }));
        }
        for subtype in [
            BinarySubtype::Generic,
            BinarySubtype::BinaryOld,
            BinarySubtype::UserDefined(128),
        ] {
            for bytes in [vec![], vec![0], vec![1], vec![0, 0], vec![255; 5]] {
                values.push(Bson::Binary(Binary { subtype, bytes }));
            }
        }
        values.push(Bson::RegularExpression(Regex {
            pattern: "a".into(),
            options: "".into(),
        }));
        values.push(Bson::RegularExpression(Regex {
            pattern: "a".into(),
            options: "i".into(),
        }));
        for bytes in [vec![], vec![0], vec![255], vec![0; 4], vec![255; 8]] {
            use bson::RawLegacy;
            for value in [
                RawLegacy::BinaryOld(bytes.clone()),
                RawLegacy::Symbol(bytes.clone()),
                RawLegacy::JavaScriptCode(bytes.clone()),
                RawLegacy::JavaScriptCodeWithScope {
                    code: bytes.clone(),
                    scope: doc! {"v": 1},
                },
                RawLegacy::DbPointer {
                    namespace: bytes.clone(),
                    id: bson::oid::ObjectId::from_bytes([0; 12]),
                },
                RawLegacy::RegularExpression {
                    pattern: bytes.clone(),
                    options: vec![255],
                },
            ] {
                values.push(Bson::RawLegacy(Box::new(value)));
            }
        }
        let nested = values
            .iter()
            .take(32)
            .cloned()
            .map(|value| Bson::Document(doc! {"v": [value]}))
            .collect::<Vec<_>>();
        values.extend(nested);
        for value in &values {
            let encoded = encode(value).unwrap();
            for descending in [false, true] {
                let mut key: Vec<_> = encoded
                    .iter()
                    .map(|byte| if descending { !byte } else { *byte })
                    .collect();
                key.extend([0, 255, 17, 0, 0]);
                assert_eq!(
                    component_len(&key, descending).unwrap(),
                    encoded.len(),
                    "{value:?}"
                );
                for end in 0..encoded.len() {
                    assert!(
                        component_len(&key[..end], descending).is_err(),
                        "truncated {value:?} at {end}"
                    );
                }
            }
        }
        let keys = values
            .iter()
            .map(|value| encode(value).unwrap())
            .collect::<Vec<_>>();
        for (i, left) in values.iter().enumerate() {
            for (j, right) in values.iter().enumerate() {
                let wanted = crate::compare::compare(left, right).unwrap();
                assert_eq!(keys[i].cmp(&keys[j]), wanted, "{left:?} versus {right:?}");
                if wanted != std::cmp::Ordering::Equal {
                    assert!(
                        !keys[i].starts_with(&keys[j]),
                        "distinct ordered values share a complete prefix"
                    );
                }
            }
        }
    }
}
