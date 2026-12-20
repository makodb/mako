//! BSON comparison with operation collation. Predicate type bracketing is
//! applied by the query matcher; nested objects use the complete BSON ordering.
use crate::error::{Error, Result};
use crate::key::compare_numbers;
use bson::{Bson, Document};
use std::cmp::Ordering;

pub(crate) fn rank(value: &Bson) -> i32 {
    use bson::spec::ElementType::*;
    match value.element_type() {
        MinKey => -1,
        Undefined => 0,
        Null => 5,
        Int32 | Int64 | Double | Decimal128 => 10,
        String | Symbol => 15,
        EmbeddedDocument => 20,
        Array => 25,
        Binary => 30,
        ObjectId => 35,
        Boolean => 40,
        DateTime => 45,
        Timestamp => 47,
        RegularExpression => 50,
        DbPointer => 55,
        JavaScriptCode => 60,
        JavaScriptCodeWithScope => 65,
        MaxKey => 127,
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
        return crate::collation::compare(
            crate::legacy_value::text(left).unwrap(),
            crate::legacy_value::text(right).unwrap(),
        );
    }
    if matches!(left, Bson::RawLegacy(_)) || matches!(right, Bson::RawLegacy(_)) {
        return Ok(match rank(left) {
            30 => {
                let l = crate::codec::encode(&bson::doc! {"": left.clone()})?;
                let r = crate::codec::encode(&bson::doc! {"": right.clone()})?;
                l.len().cmp(&r.len()).then_with(|| l[10..].cmp(&r[10..]))
            }
            50 => crate::legacy_value::regex(left)
                .unwrap()
                .cmp(&crate::legacy_value::regex(right).unwrap()),
            55 => {
                let l = crate::codec::encode(&bson::doc! {"": left.clone()})?;
                let r = crate::codec::encode(&bson::doc! {"": right.clone()})?;
                l.len().cmp(&r.len()).then_with(|| l[10..].cmp(&r[10..]))
            }
            60 => crate::legacy_value::text(left)
                .unwrap()
                .cmp(crate::legacy_value::text(right).unwrap()),
            65 => {
                let (lc, ls) = crate::legacy_value::scope(left).unwrap();
                let (rc, rs) = crate::legacy_value::scope(right).unwrap();
                let order = lc.cmp(rc);
                if order == Ordering::Equal {
                    compare_documents(ls, rs)?
                } else {
                    order
                }
            }
            _ => unreachable!("raw legacy comparison rank"),
        });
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

pub(crate) fn compare_documents(left: &Document, right: &Document) -> Result<Ordering> {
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

/// The classic Value comparator has a historical DBPointer distinction: equal
/// namespace lengths are followed by ObjectId comparison, ignoring namespace
/// contents. BSON predicates and index keys still compare the namespace bytes.
pub(crate) fn classic(left: &Bson, right: &Bson) -> Result<Ordering> {
    if rank(left) != rank(right) {
        return compare(left, right);
    }
    if rank(left) == 55 {
        let l = crate::codec::encode(&bson::doc! {"":left.clone()})?;
        let r = crate::codec::encode(&bson::doc! {"":right.clone()})?;
        return Ok(l
            .len()
            .cmp(&r.len())
            .then_with(|| l[l.len() - 13..l.len() - 1].cmp(&r[r.len() - 13..r.len() - 1])));
    }
    match (left, right) {
        (Bson::Document(left), Bson::Document(right)) => {
            for ((lk, lv), (rk, rv)) in left.iter().zip(right) {
                let order = rank(lv).cmp(&rank(rv)).then_with(|| lk.cmp(rk));
                if order != Ordering::Equal {
                    return Ok(order);
                }
                let order = classic(lv, rv)?;
                if order != Ordering::Equal {
                    return Ok(order);
                }
            }
            Ok(left.len().cmp(&right.len()))
        }
        (Bson::Array(left), Bson::Array(right)) => {
            for (left, right) in left.iter().zip(right) {
                let order = classic(left, right)?;
                if order != Ordering::Equal {
                    return Ok(order);
                }
            }
            Ok(left.len().cmp(&right.len()))
        }
        _ => compare(left, right),
    }
}
