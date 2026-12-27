//! Convert scalar values to the integer domains used by BSON Column.
use super::{invalid, Result};
use bson::{oid::ObjectId, Binary, Bson, DateTime, Decimal128, Timestamp};

pub(super) const RAW: u8 = 0x80;
const SCALE: [f64; 5] = [1., 10., 100., 10000., 100000000.];
// The varying counter and timestamp bytes of an ObjectId are interleaved
// from least significant to most significant. The process bytes are fixed.
const OID_BYTES: [usize; 7] = [11, 3, 10, 2, 9, 1, 0];

fn factor(scale: u8) -> Option<f64> {
    SCALE
        .get(usize::from((scale >> 4).checked_sub(9)?))
        .copied()
}

fn double(value: f64, scale: u8) -> Option<i64> {
    if scale == RAW {
        return Some(value.to_bits() as i64);
    }
    let scale = factor(scale)?;
    let number = (value * scale).round() as i64;
    ((number as f64 / scale).to_bits() == value.to_bits()).then_some(number)
}

pub(super) fn scale(values: &[Option<&Bson>]) -> u8 {
    let numbers = || values.iter().flatten().filter_map(|v| v.as_f64());
    if values
        .iter()
        .flatten()
        .any(|v| !matches!(v, Bson::Double(_)))
        || numbers().next().is_none()
    {
        return RAW;
    }
    (9..=13)
        .map(|n| n << 4)
        .find(|s| numbers().all(|n| double(n, *s).is_some()))
        .unwrap_or(RAW)
}

fn oid(value: &ObjectId) -> i64 {
    let bytes = value.bytes();
    let mut out = [0; 8];
    for (digit, index) in OID_BYTES.iter().enumerate() {
        out[digit] = bytes[*index];
    }
    i64::from_le_bytes(out)
}

fn timestamp(value: &Timestamp) -> i64 {
    ((i64::from(value.time)) << 32) | i64::from(value.increment)
}

fn numeric(value: &Bson, scale: u8) -> Option<i64> {
    Some(match value {
        Bson::Int32(n) => i64::from(*n),
        Bson::Int64(n) => *n,
        Bson::Double(n) => return double(*n, scale),
        Bson::Boolean(b) => i64::from(*b),
        Bson::DateTime(t) => t.timestamp_millis(),
        Bson::Timestamp(t) => timestamp(t),
        Bson::ObjectId(id) => oid(id),
        _ => return None,
    })
}

fn wide(value: &Bson) -> Option<i128> {
    let mut bytes = [0; 16];
    match value {
        Bson::Decimal128(n) => bytes = n.bytes(),
        Bson::Binary(bin) if bin.bytes.len() <= 16 => {
            bytes[..bin.bytes.len()].copy_from_slice(&bin.bytes)
        }
        Bson::String(_) | Bson::RawString(_) | Bson::JavaScriptCode(_) => {
            let text = match value {
                Bson::JavaScriptCode(s) => s.as_bytes(),
                _ => value.as_string_bytes()?,
            };
            if text.len() > 16 || text.first() == Some(&0) {
                return None;
            }
            for (slot, byte) in bytes.iter_mut().zip(text.iter().rev()) {
                *slot = *byte;
            }
        }
        _ => return None,
    }
    Some(i128::from_le_bytes(bytes))
}

fn second_order(value: &Bson) -> bool {
    matches!(
        value,
        Bson::Timestamp(_) | Bson::DateTime(_) | Bson::ObjectId(_)
    )
}

pub(super) fn encode(old: &Bson, new: &Bson, previous: &mut i64, scale: u8) -> Option<u64> {
    if old.element_type() != new.element_type() {
        return None;
    }
    match (old, new) {
        (Bson::ObjectId(a), Bson::ObjectId(b)) if a.bytes()[4..9] != b.bytes()[4..9] => {
            return None
        }
        (Bson::Binary(a), Bson::Binary(b))
            if a.subtype != b.subtype || a.bytes.len() != b.bytes.len() =>
        {
            return None
        }
        _ => (),
    }
    if let Some(value) = numeric(new, scale) {
        let delta = value.wrapping_sub(numeric(old, scale)?);
        let n = if second_order(new) {
            let n = delta.wrapping_sub(*previous);
            *previous = delta;
            n
        } else {
            delta
        };
        return Some(((n << 1) ^ (n >> 63)) as u64);
    }
    if let Some(value) = wide(new) {
        let n = value.wrapping_sub(wide(old)?);
        return u64::try_from(((n << 1) ^ (n >> 127)) as u128).ok();
    }
    match new {
        Bson::Null | Bson::Undefined | Bson::MinKey | Bson::MaxKey => Some(0),
        _ => None,
    }
}

pub(super) fn decode(old: &Bson, encoded: u128, previous: &mut i64, scale: u8) -> Result<Bson> {
    if scale != RAW && !matches!(old, Bson::Double(_)) {
        return Err(invalid());
    }
    let difference = ((encoded >> 1) as i128) ^ -((encoded & 1) as i128);
    if difference == 0 && !second_order(old) {
        return Ok(old.clone());
    }
    if let Some(base) = numeric(old, scale) {
        let mut delta = i64::try_from(difference).map_err(|_| invalid())?;
        if second_order(old) {
            delta = delta.wrapping_add(*previous);
            *previous = delta;
        }
        let n = base.wrapping_add(delta);
        return Ok(match old {
            Bson::Int32(_) => Bson::Int32(n as i32),
            Bson::Int64(_) => Bson::Int64(n),
            Bson::DateTime(_) => Bson::DateTime(DateTime::from_millis(n)),
            Bson::Timestamp(_) => Bson::Timestamp(Timestamp {
                time: (n >> 32) as u32,
                increment: n as u32,
            }),
            Bson::Boolean(_) if matches!(n, 0 | 1) => Bson::Boolean(n != 0),
            Bson::ObjectId(id) => {
                let mut bytes = id.bytes();
                for (index, part) in OID_BYTES.iter().zip(n.to_le_bytes()) {
                    bytes[*index] = part;
                }
                Bson::ObjectId(ObjectId::from_bytes(bytes))
            }
            Bson::Double(_) if scale == RAW => Bson::Double(f64::from_bits(n as u64)),
            Bson::Double(_) => Bson::Double(n as f64 / factor(scale).ok_or_else(invalid)?),
            _ => return Err(invalid()),
        });
    }
    let bytes = wide(old)
        .unwrap_or_default()
        .wrapping_add(difference)
        .to_le_bytes();
    Ok(match old {
        Bson::String(_) | Bson::RawString(_) | Bson::JavaScriptCode(_) => {
            let end = bytes.iter().rposition(|b| *b != 0).map_or(0, |i| i + 1);
            let value: Vec<_> = bytes[..end].iter().rev().copied().collect();
            if matches!(old, Bson::JavaScriptCode(_)) {
                Bson::JavaScriptCode(String::from_utf8(value).map_err(|_| invalid())?)
            } else {
                Bson::from_string_bytes(value)
            }
        }
        Bson::Binary(bin) if bin.bytes.len() <= 16 => Bson::Binary(Binary {
            subtype: bin.subtype,
            bytes: bytes[..bin.bytes.len()].to_vec(),
        }),
        Bson::Decimal128(_) => Bson::Decimal128(Decimal128::from_bytes(bytes)),
        _ => return Err(invalid()),
    })
}
