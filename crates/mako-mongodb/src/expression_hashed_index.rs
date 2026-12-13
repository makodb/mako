//! BSON hashing for the persisted MongoDB hashed-index representation.
use crate::{
    error::{Error, Result},
    expression_value::{Data, Value},
};
use bson::{Bson, RawLegacy};

#[path = "expression_hash_md5.rs"]
mod md5;
use md5::Md5;

pub(crate) fn key(value: &Bson) -> Result<Bson> {
    let mut digest = Md5::new();
    digest.update(&0i32.to_le_bytes());
    scalar(&mut digest, value, None)?;
    Ok(Bson::Int64(i64::from_le_bytes(
        digest.finish()[..8].try_into().unwrap(),
    )))
}

pub(super) fn evaluate(input: Option<Value>) -> Result<Value> {
    let input = input
        .filter(|value| !value.is_missing())
        .unwrap_or_else(Value::null);
    let input = normalize_pointers(&input)?;
    // The reference constructs BSON before hashing. Validate size and depth
    // without expanding shared arrays or copying string payloads.
    input.validate_planned_expression().map_err(|failure| {
        match failure.code {
            15 => Error::new(15, "Overflow", "cannot convert document to BSON because it exceeds the limit of 200 levels of nesting"),
            13548 => buffer_overflow(&input),
            _ => failure,
        }
    })?;
    let mut digest = Md5::new();
    digest.update(&0i32.to_le_bytes());
    shared(&mut digest, &input, None)?;
    Value::from_bson(Bson::Int64(i64::from_le_bytes(
        digest.finish()[..8].try_into().unwrap(),
    )))
}

// Scalar DBPointer values read their namespace as a C string. Uncached
// object fields and scoped JavaScript keep raw BSON instead. Follow the same
// cached-field selection as the serializer, rebuilding only changed nodes.
fn normalize_pointers(input: &Value) -> Result<Value> {
    use std::collections::HashMap;
    let mut copies: HashMap<usize, Value> = HashMap::new();
    let mut pending = vec![(input, 0usize, input.serialized_fields())];
    while let Some((value, index, cached)) = pending.last() {
        let value = *value;
        let index = *index;
        if copies.contains_key(&value.identity()) {
            pending.pop();
            continue;
        }
        let child = match value.data() {
            Data::Missing => {
                copies.insert(value.identity(), value.clone());
                pending.pop();
                continue;
            }
            Data::Scalar(scalar) => {
                let copy = normalized_pointer(scalar)?
                    .map(Value::from_bson)
                    .transpose()?
                    .unwrap_or_else(|| value.clone());
                copies.insert(value.identity(), copy);
                pending.pop();
                continue;
            }
            Data::Array(values) => values.get(index),
            Data::Object { fields, .. } => {
                let position = cached
                    .as_ref()
                    .map_or(Some(index), |indices| indices.get(index).copied());
                position
                    .and_then(|index| fields.get(index))
                    .map(|(_, child)| child)
            }
        };
        if let Some(child) = child {
            pending.last_mut().unwrap().1 += 1;
            if !copies.contains_key(&child.identity()) {
                pending.push((child, 0, child.serialized_fields()));
            }
            continue;
        }
        let changed = |child: &Value| {
            copies
                .get(&child.identity())
                .is_some_and(|copy| copy.identity() != child.identity())
        };
        let changed = match value.data() {
            Data::Array(values) => values.iter().any(changed),
            Data::Object { fields, .. } => fields.iter().enumerate().any(|(index, (_, child))| {
                cached
                    .as_ref()
                    .is_none_or(|indices| indices.contains(&index))
                    && changed(child)
            }),
            _ => false,
        };
        let copy = if changed {
            value.map_serialized_children(|child| copies[&child.identity()].clone())
        } else {
            value.clone()
        };
        copies.insert(value.identity(), copy);
        pending.pop();
    }
    Ok(copies
        .remove(&input.identity())
        .expect("normalized root value"))
}

fn normalized_pointer(value: &Bson) -> Result<Option<Bson>> {
    fn trimmed(namespace: &[u8], id: bson::oid::ObjectId) -> Option<Bson> {
        namespace.iter().position(|byte| *byte == 0).map(|end| {
            Bson::RawLegacy(Box::new(RawLegacy::DbPointer {
                namespace: namespace[..end].to_vec(),
                id,
            }))
        })
    }
    match value {
        Bson::RawLegacy(value) => match value.as_ref() {
            RawLegacy::DbPointer { namespace, id } => Ok(trimmed(namespace, *id)),
            _ => Ok(None),
        },
        Bson::DbPointer(_) => {
            // This BSON library keeps the ordinary pointer's fields private.
            let bytes = crate::codec::encode(&bson::doc! {"": value.clone()})?;
            let length = i32::from_le_bytes(bytes[6..10].try_into().unwrap()) as usize;
            let id = bson::oid::ObjectId::from_bytes(
                bytes[10 + length..bytes.len() - 1].try_into().unwrap(),
            );
            Ok(trimmed(&bytes[10..10 + length - 1], id))
        }
        _ => Ok(None),
    }
}

// Values share their payloads, so a large BSON array can be rejected without
// allocating it. Walk only the subtree that crosses the builder's byte limit
// to report the first failed growth, rather than the final document size.
fn buffer_overflow(input: &Value) -> Error {
    const LIMIT: usize = 125 * 1024 * 1024;
    fn grow(bytes: &mut usize, amount: usize) -> Result<()> {
        *bytes = bytes.saturating_add(amount);
        if *bytes > LIMIT {
            Err(Error::new(
                13548,
                "Location13548",
                format!("BufBuilder attempted to grow() to {bytes} bytes, past the 125MB limit."),
            ))
        } else {
            Ok(())
        }
    }
    fn append(value: &Value, header: usize, bytes: &mut usize) -> Result<()> {
        if value.is_missing() {
            return Ok(());
        }
        let total = header.saturating_add(value.bytes());
        if bytes.saturating_add(total) <= LIMIT {
            return grow(bytes, total);
        }
        grow(bytes, 1)?;
        grow(bytes, header - 1)?;
        match value.data() {
            Data::Array(values) => {
                grow(bytes, 4)?;
                grow(bytes, 1)?;
                for (index, child) in values
                    .iter()
                    .filter(|value| !value.is_missing())
                    .enumerate()
                {
                    append(child, index.to_string().len() + 2, bytes)?;
                }
            }
            Data::Object { fields, .. } => {
                grow(bytes, 4)?;
                grow(bytes, 1)?;
                let cached = value.serialized_fields();
                for (index, (name, child)) in fields
                    .iter()
                    .enumerate()
                    .filter(|(_, (_, value))| !value.is_missing())
                {
                    if cached
                        .as_ref()
                        .is_none_or(|indices| indices.contains(&index))
                    {
                        append(child, name.len() + 2, bytes)?;
                    } else {
                        grow(bytes, name.len() + 2 + child.bytes())?;
                    }
                }
            }
            Data::Scalar(scalar) => {
                if let Some((code, _)) = crate::legacy_value::scope(scalar) {
                    // Code-with-scope writes its code before copying the
                    // already encoded scope document into the builder.
                    grow(bytes, 4)?;
                    grow(bytes, 4)?;
                    grow(bytes, code.len() + 1)?;
                    grow(bytes, value.bytes() - 8 - code.len() - 1)?;
                } else {
                    grow(bytes, value.bytes())?;
                }
            }
            Data::Missing => unreachable!(),
        }
        Ok(())
    }
    append(input, 2, &mut 5).expect_err("validated BSON exceeds the buffer limit")
}

fn prefix(digest: &mut Md5, canonical: i32, name: Option<&[u8]>) {
    digest.update(&canonical.to_le_bytes());
    if let Some(name) = name {
        digest.update(name);
        digest.update(&[0]);
    }
}

fn shared(digest: &mut Md5, value: &Value, name: Option<&[u8]>) -> Result<()> {
    match value.data() {
        Data::Missing => unreachable!("missing hash members are omitted"),
        Data::Scalar(value) => scalar(digest, value, name)?,
        Data::Array(values) => {
            prefix(digest, 25, name);
            for (index, child) in values
                .iter()
                .filter(|value| !value.is_missing())
                .enumerate()
            {
                shared(digest, child, Some(index.to_string().as_bytes()))?;
            }
            prefix(digest, 0, None);
        }
        Data::Object { fields, .. } => {
            prefix(digest, 20, name);
            for (name, child) in fields.iter().filter(|(_, value)| !value.is_missing()) {
                shared(digest, child, Some(name.as_bytes()))?;
            }
            prefix(digest, 0, None);
        }
    }
    Ok(())
}

fn scalar(digest: &mut Md5, value: &Bson, name: Option<&[u8]>) -> Result<()> {
    let canonical = match value.element_type() as u8 {
        255 => -1,
        127 => 127,
        6 => 0,
        10 => 5,
        1 | 16 | 18 | 19 => 10,
        2 | 14 => 15,
        3 => 20,
        4 => 25,
        5 => 30,
        7 => 35,
        8 => 40,
        9 => 45,
        17 => 47,
        11 => 50,
        12 => 55,
        13 => 60,
        15 => 65,
        _ => unreachable!("validated BSON hash type"),
    };
    prefix(digest, canonical, name);
    if canonical == 10 {
        // Historical hashes retain the overflowing double cast at exactly
        // positive 2^63. Decimal128 uses nearest-even rounding instead.
        let integer = if matches!(value, Bson::Double(value) if *value == -(i64::MIN as f64)) {
            i64::MIN
        } else {
            crate::key::numeric_i64(value)?.expect("numeric BSON hash type")
        };
        digest.update(&integer.to_le_bytes());
    } else if let Some((code, scope)) = crate::legacy_value::scope(value) {
        digest.update(code);
        digest.update(&[0]);
        for (name, child) in scope {
            scalar(digest, child, Some(name.as_bytes()))?;
        }
        prefix(digest, 0, None);
    } else if let Some(text) = crate::legacy_value::text(value) {
        string(digest, text);
    } else if let Some((pattern, options)) = crate::legacy_value::regex(value) {
        digest.update(pattern);
        digest.update(&[0]);
        digest.update(options);
        digest.update(&[0]);
    } else {
        match value {
            Bson::Document(fields) => {
                for (name, child) in fields {
                    scalar(digest, child, Some(name.as_bytes()))?;
                }
                prefix(digest, 0, None);
            }
            Bson::Array(values) => {
                for (index, child) in values.iter().enumerate() {
                    scalar(digest, child, Some(index.to_string().as_bytes()))?;
                }
                prefix(digest, 0, None);
            }
            Bson::Binary(value) => {
                let old = value.subtype == bson::spec::BinarySubtype::BinaryOld;
                let length = value.bytes.len() as i32;
                digest.update(&(length + if old { 4 } else { 0 }).to_le_bytes());
                digest.update(&[u8::from(value.subtype)]);
                if old {
                    digest.update(&length.to_le_bytes());
                }
                digest.update(&value.bytes);
            }
            Bson::RawLegacy(value) => match value.as_ref() {
                RawLegacy::BinaryOld(bytes) => {
                    digest.update(&(bytes.len() as i32).to_le_bytes());
                    digest.update(&[2]);
                    digest.update(bytes);
                }
                RawLegacy::DbPointer { namespace, id } => {
                    string(digest, namespace);
                    digest.update(&id.bytes());
                }
                _ => unreachable!("legacy hash payload handled above"),
            },
            Bson::ObjectId(value) => digest.update(&value.bytes()),
            Bson::DateTime(value) => digest.update(&value.timestamp_millis().to_le_bytes()),
            Bson::Timestamp(value) => {
                digest.update(&value.increment.to_le_bytes());
                digest.update(&value.time.to_le_bytes());
            }
            Bson::Boolean(value) => digest.update(&[u8::from(*value)]),
            Bson::Null | Bson::Undefined | Bson::MinKey | Bson::MaxKey => (),
            Bson::DbPointer(_) => {
                let bytes = crate::codec::encode(&bson::doc! {"": value.clone()})?;
                digest.update(&bytes[6..bytes.len() - 1]);
            }
            _ => unreachable!("BSON hash payload handled above"),
        }
    }
    Ok(())
}

fn string(digest: &mut Md5, value: &[u8]) {
    digest.update(&((value.len() + 1) as i32).to_le_bytes());
    digest.update(value);
    digest.update(&[0]);
}

#[cfg(test)]
mod tests {
    use super::*;
    fn bytes(text: &str) -> Vec<u8> {
        text.as_bytes()
            .chunks_exact(2)
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect()
    }
    #[test]
    fn hashes_match_reference_values_and_legacy_payloads() {
        for (fixture, column) in [
            (include_str!("../tests/fixtures/hashed_index.tsv"), 2),
            (include_str!("../tests/fixtures/hashed_index_raw.tsv"), 1),
        ] {
            for (index, line) in fixture
                .lines()
                .filter(|line| !line.starts_with('#'))
                .enumerate()
            {
                let fields: Vec<_> = line.split('\t').collect();
                let mut input = crate::codec::decode(&bytes(fields[0])).unwrap();
                let mut value = Value::from_bson(input.remove("").unwrap()).unwrap();
                // Raw fixtures wrap the scalar operand with computed object
                // expressions, not literal BSON objects. Keep their fields
                // evaluated while leaving scoped JavaScript payloads raw.
                if column == 1 {
                    if let Some(fields) = value.fields() {
                        value = Value::object(fields.to_vec());
                    }
                }
                let expected = fields[column].parse::<i64>().unwrap();
                let actual = evaluate(Some(value)).unwrap();
                assert_eq!(
                    actual.scalar(),
                    Some(&Bson::Int64(expected)),
                    "fixture {column}, row {index}"
                );
            }
        }
        assert_eq!(
            evaluate(None).unwrap().scalar(),
            evaluate(Some(Value::null())).unwrap().scalar()
        );
    }
}
