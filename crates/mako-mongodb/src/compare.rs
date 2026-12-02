//! BSON comparison with simple binary collation. Predicate type bracketing is
//! applied by the query matcher; nested objects use the complete BSON ordering.
use crate::error::{Error, Result};
use crate::key::compare_numbers;
use bson::{Bson, Document};
use std::cmp::Ordering;

pub(crate) fn rank(value: &Bson) -> i32 {
    match value {
        Bson::MinKey => -1,
        Bson::Undefined => 0,
        Bson::Null => 5,
        Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_) | Bson::Decimal128(_) => 10,
        Bson::String(_) | Bson::RawString(_) | Bson::Symbol(_) => 15,
        Bson::Document(_) => 20,
        Bson::Array(_) => 25,
        Bson::Binary(_) => 30,
        Bson::ObjectId(_) => 35,
        Bson::Boolean(_) => 40,
        Bson::DateTime(_) => 45,
        Bson::Timestamp(_) => 47,
        Bson::RegularExpression(_) => 50,
        Bson::DbPointer(_) => 55,
        Bson::JavaScriptCode(_) => 60,
        Bson::JavaScriptCodeWithScope(_) => 65,
        Bson::MaxKey => 127,
    }
}

pub(crate) fn is_nan(value: &Bson) -> bool {
    match value {
        Bson::Double(value) => value.is_nan(),
        Bson::Decimal128(value) => value.to_string().contains("NaN"),
        _ => false,
    }
}

pub(crate) fn compare(left: &Bson, right: &Bson) -> Result<Ordering> {
    let types = rank(left).cmp(&rank(right));
    if types != Ordering::Equal {
        return Ok(types);
    }
    if rank(left) == 10 {
        return compare_numbers(left, right);
    }
    if rank(left) == 15 {
        fn bytes(value: &Bson) -> &[u8] {
            match value {
                Bson::Symbol(text) => text.as_bytes(),
                value => value.as_string_bytes().expect("string comparison rank"),
            }
        }
        return Ok(bytes(left).cmp(bytes(right)));
    }
    Ok(match (left, right) {
        (Bson::Document(l), Bson::Document(r)) => compare_documents(l, r)?,
        (Bson::Array(l), Bson::Array(r)) => {
            for (l, r) in l.iter().zip(r) {
                let order = compare(l, r)?;
                if order != Ordering::Equal {
                    return Ok(order);
                }
            }
            l.len().cmp(&r.len())
        }
        (Bson::Binary(l), Bson::Binary(r)) => (l.bytes.len()
            + if u8::from(l.subtype) == 2 { 4 } else { 0 })
        .cmp(&(r.bytes.len() + if u8::from(r.subtype) == 2 { 4 } else { 0 }))
        .then_with(|| u8::from(l.subtype).cmp(&u8::from(r.subtype)))
        .then_with(|| l.bytes.cmp(&r.bytes)),
        (Bson::ObjectId(l), Bson::ObjectId(r)) => l.bytes().cmp(&r.bytes()),
        (Bson::Boolean(l), Bson::Boolean(r)) => l.cmp(r),
        (Bson::DateTime(l), Bson::DateTime(r)) => l.timestamp_millis().cmp(&r.timestamp_millis()),
        (Bson::Timestamp(l), Bson::Timestamp(r)) => {
            (l.time, l.increment).cmp(&(r.time, r.increment))
        }
        (Bson::RegularExpression(l), Bson::RegularExpression(r)) => l
            .pattern
            .cmp(&r.pattern)
            .then_with(|| l.options.cmp(&r.options)),
        (Bson::JavaScriptCode(l), Bson::JavaScriptCode(r)) => l.cmp(r),
        (Bson::JavaScriptCodeWithScope(l), Bson::JavaScriptCodeWithScope(r)) => {
            let code = l.code.cmp(&r.code);
            if code == Ordering::Equal {
                compare_documents(&l.scope, &r.scope)?
            } else {
                code
            }
        }
        (Bson::DbPointer(_), Bson::DbPointer(_)) => {
            // DbPointer's fields are private in the BSON crate. Its wire value
            // contains a namespace string followed by twelve ObjectId bytes.
            let encode = |value: &Bson| {
                bson::to_vec(&bson::doc! { "": value.clone() })
                    .map_err(|error| Error::new(1, "InternalError", error.to_string()))
            };
            let l = encode(left)?;
            let r = encode(right)?;
            l.len().cmp(&r.len()).then_with(|| l[10..].cmp(&r[10..]))
        }
        _ => Ordering::Equal,
    })
}

fn compare_documents(left: &Document, right: &Document) -> Result<Ordering> {
    for ((lk, lv), (rk, rv)) in left.iter().zip(right) {
        let order = rank(lv).cmp(&rank(rv)).then_with(|| lk.cmp(rk));
        if order != Ordering::Equal {
            return Ok(order);
        }
        let order = compare(lv, rv)?;
        if order != Ordering::Equal {
            return Ok(order);
        }
    }
    Ok(left.len().cmp(&right.len()))
}
