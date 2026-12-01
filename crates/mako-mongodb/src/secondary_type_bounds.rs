//! Complete type boundaries before concatenating compound seek components.
use crate::{
    error::Result,
    index_bounds::{Bounds, Endpoint},
    ordered_key::encode,
};
use bson::{oid::ObjectId, Bson, Document};

pub(crate) fn normalize(bounds: Bounds) -> Result<Bounds> {
    let mut output = Bounds::empty();
    for interval in bounds.intervals {
        output = output.union(Bounds::range(
            endpoint(interval.lower, true)?,
            endpoint(interval.upper, false)?,
        ));
    }
    Ok(output)
}

fn endpoint(endpoint: Endpoint, lower: bool) -> Result<Endpoint> {
    if endpoint.key.len() != 1 {
        return Ok(endpoint);
    }
    let empty_binary = || {
        Bson::Binary(bson::Binary {
            subtype: bson::spec::BinarySubtype::Generic,
            bytes: Vec::new(),
        })
    };
    let empty_regex = || {
        Bson::RegularExpression(bson::Regex {
            pattern: String::new(),
            options: String::new(),
        })
    };
    let timestamp = |n| {
        Bson::Timestamp(bson::Timestamp {
            time: n,
            increment: n,
        })
    };
    // A raw type prefix is before every payload of that type, regardless of
    // the prefix's inclusive bit. A gap after a finite type can use its maximum
    // on an upper bound and the next type's minimum on a lower bound.
    let (value, inclusive) = match endpoint.key[0] {
        3 => {
            if lower {
                (Bson::Null, true)
            } else {
                (Bson::Undefined, true)
            }
        }
        8 => {
            if lower {
                (Bson::Double(f64::NAN), true)
            } else {
                (Bson::Null, true)
            }
        }
        12 => (Bson::Double(f64::NAN), lower),
        13 => {
            if lower {
                (Bson::String(String::new()), true)
            } else {
                (Bson::Double(f64::INFINITY), true)
            }
        }
        17 => (Bson::String(String::new()), lower),
        18 | 22 => (Bson::Document(Document::new()), lower),
        23 | 27 => (Bson::Array(Vec::new()), lower),
        28 | 32 => (empty_binary(), lower),
        33 | 37 => (Bson::ObjectId(ObjectId::from_bytes([0; 12])), lower),
        38 => {
            if lower {
                (Bson::Boolean(false), true)
            } else {
                (Bson::ObjectId(ObjectId::from_bytes([255; 12])), true)
            }
        }
        42 => (Bson::Boolean(false), lower),
        43 => {
            if lower {
                (Bson::DateTime(bson::DateTime::from_millis(i64::MIN)), true)
            } else {
                (Bson::Boolean(true), true)
            }
        }
        47 => (Bson::DateTime(bson::DateTime::from_millis(i64::MIN)), lower),
        48 => {
            if lower {
                (timestamp(0), true)
            } else {
                (Bson::DateTime(bson::DateTime::from_millis(i64::MAX)), true)
            }
        }
        49 => (timestamp(0), lower),
        50 => {
            if lower {
                (empty_regex(), true)
            } else {
                (timestamp(u32::MAX), true)
            }
        }
        52 => (empty_regex(), lower),
        53 | 57 => {
            // DBPointer has no public constructor in bson. Its smallest ordered
            // payload is an empty, null-terminated namespace and a zero ObjectId.
            let mut key = vec![57];
            key.extend(1u32.to_be_bytes());
            key.extend([0; 13]);
            return Ok(Endpoint::new(key, lower));
        }
        58 | 62 => (Bson::JavaScriptCode(String::new()), lower),
        63 | 67 => (
            Bson::JavaScriptCodeWithScope(bson::JavaScriptCodeWithScope {
                code: String::new(),
                scope: Document::new(),
            }),
            lower,
        ),
        68 => (Bson::MaxKey, lower),
        // MinKey, undefined, null and MaxKey are complete one-byte values.
        _ => return Ok(endpoint),
    };
    Ok(Endpoint::new(encode(&value)?, inclusive))
}
