//! Client-visible binary RecordIds for clustered records. The value encodes
//! the comparison key, without a field name, end discriminator or type bits.
//! The durable Mako key remains independent of this wire representation.
use crate::{
    error::{Error, Result},
    legacy_value,
};
use bson::{spec::BinarySubtype, Binary, Bson, Document};

const MAX: usize = 8 * 1024 * 1024;
mod decimal;

pub(crate) fn encode(value: &Bson) -> Result<Bson> {
    let mut bytes = Vec::new();
    append(value, &mut bytes)?;
    if bytes.len() > MAX {
        return Err(Error::new(
            5894900,
            "Location5894900",
            format!(
                "Size of RecordId ({}) is above limit of {MAX} bytes",
                bytes.len()
            ),
        ));
    }
    Ok(Bson::Binary(Binary {
        subtype: BinarySubtype::Generic,
        bytes,
    }))
}

pub(crate) fn metadata(
    document: &Document,
    id: Option<i64>,
    clustered: bool,
) -> Result<Option<Bson>> {
    if !clustered {
        return Ok(id.map(Bson::Int64));
    }
    let Some(id) = document.get("_id") else {
        return Ok(None);
    };
    let key = crate::collation::identifier_key(id)?;
    encode(key.get("_id").expect("identifier key")).map(Some)
}

fn tag(value: &Bson) -> u8 {
    match crate::compare::rank(value) {
        -1 => 10,
        0 => 15,
        5 => 20,
        10 => 30,
        15 => 60,
        20 => 70,
        25 => 80,
        30 => 90,
        35 => 100,
        40 => 110,
        45 => 120,
        47 => 130,
        50 => 140,
        55 => 150,
        60 => 160,
        65 => 170,
        127 => 240,
        _ => unreachable!("BSON rank"),
    }
}

fn cstring(s: &[u8], out: &mut Vec<u8>) {
    out.extend_from_slice(s);
    out.push(0);
}

fn escaped(s: &[u8], out: &mut Vec<u8>) {
    for byte in s {
        out.push(*byte);
        if *byte == 0 {
            out.push(255);
        }
    }
    out.push(0);
}

fn object(value: &Document, out: &mut Vec<u8>) -> Result<()> {
    for (field, item) in value {
        out.push(tag(item));
        cstring(field.as_bytes(), out);
        append(item, out)?;
    }
    out.push(0);
    Ok(())
}

fn binary(bytes: &[u8], subtype: u8, nested: bool, out: &mut Vec<u8>) {
    let len = bytes.len() + if nested { 4 } else { 0 };
    if len >= 255 {
        out.push(255);
        out.extend((len as u32).to_be_bytes());
    } else {
        out.push(len as u8);
    }
    out.push(subtype);
    if nested {
        out.extend((bytes.len() as u32).to_le_bytes());
    }
    out.extend_from_slice(bytes);
}

fn append(value: &Bson, out: &mut Vec<u8>) -> Result<()> {
    let kind = tag(value);
    if kind == 30 {
        return number(value, out);
    }
    out.push(kind);
    match value {
        Bson::MinKey | Bson::MaxKey | Bson::Null | Bson::Undefined => (),
        Bson::Boolean(true) => *out.last_mut().unwrap() += 1,
        Bson::Boolean(false) => (),
        Bson::Document(v) => object(v, out)?,
        Bson::Array(items) => {
            for item in items {
                append(item, out)?;
            }
            out.push(0);
        }
        Bson::ObjectId(v) => out.extend(v.bytes()),
        Bson::DateTime(v) => out.extend(((v.timestamp_millis() as u64) ^ (1 << 63)).to_be_bytes()),
        Bson::Timestamp(v) => {
            out.extend(v.time.to_be_bytes());
            out.extend(v.increment.to_be_bytes());
        }
        Bson::Binary(v) => binary(&v.bytes, v.subtype.into(), u8::from(v.subtype) == 2, out),
        Bson::RawLegacy(raw) if matches!(raw.as_ref(), bson::RawLegacy::BinaryOld(_)) => {
            let bson::RawLegacy::BinaryOld(bytes) = raw.as_ref() else {
                unreachable!()
            };
            binary(bytes, 2, false, out);
        }
        _ if kind == 60 || kind == 160 => escaped(legacy_value::text(value).unwrap(), out),
        _ if kind == 140 => {
            let (pattern, options) = legacy_value::regex(value).unwrap();
            cstring(pattern, out);
            cstring(options, out);
        }
        _ if kind == 170 => {
            let (code, scope) = legacy_value::scope(value).unwrap();
            escaped(code, out);
            object(scope, out)?;
        }
        _ if kind == 150 => {
            let bytes = crate::codec::encode(&bson::doc! {"":value})?;
            let length = u32::from_le_bytes(bytes[6..10].try_into().unwrap()) - 1;
            out.extend(length.to_be_bytes());
            out.extend(&bytes[10..10 + length as usize]);
            out.extend(&bytes[bytes.len() - 13..bytes.len() - 1]);
        }
        _ => unreachable!("BSON type"),
    }
    Ok(())
}

fn integer(n: u64, fraction: Option<f64>, out: &mut Vec<u8>) {
    let payload = (n << 1) | u64::from(fraction.is_some());
    let skip = (payload.leading_zeros() / 8) as usize;
    out.push(50 - skip as u8);
    out.extend(&payload.to_be_bytes()[skip..]);
    if let Some(fraction) = fraction {
        let scaled = (fraction * (1u64 << (skip * 8)) as f64) as u64;
        out.extend(&scaled.to_be_bytes()[8 - skip..]);
    }
}

fn double(x: f64, out: &mut Vec<u8>) {
    if x.is_nan() {
        out.push(30);
    } else if x == 0.0 {
        out.push(41);
    } else if x < 1.0 {
        out.push(42);
        let bits = if x.to_bits() >= 0x3000_0000_0000_0000 {
            x.to_bits() << 2
        } else {
            let scaled = x * f64::from_bits((1023 + 256) << 52);
            (scaled.to_bits() << 1) + (1 << 62)
        };
        out.extend(bits.to_be_bytes());
    } else if x < (1u64 << 63) as f64 {
        let fract = x.fract();
        integer(x as u64, (fract != 0.0).then_some(fract), out);
    } else {
        out.push(51);
        let bits = if x.is_infinite() {
            u64::MAX
        } else {
            (x.to_bits() << 1) & (u64::MAX >> 1)
        };
        out.extend(bits.to_be_bytes());
    }
}

fn number(value: &Bson, out: &mut Vec<u8>) -> Result<()> {
    let start = out.len();
    let negative = match value {
        Bson::Int32(_) | Bson::Int64(_) => {
            let n = match value {
                Bson::Int32(v) => i64::from(*v),
                Bson::Int64(v) => *v,
                _ => unreachable!(),
            };
            match n {
                0 => out.push(41),
                i64::MIN => double((1u64 << 63) as f64, out),
                _ => integer(n.unsigned_abs(), None, out),
            }
            n < 0
        }
        Bson::Double(v) => {
            double(v.abs(), out);
            *v < 0.0
        }
        Bson::Decimal128(v) => {
            if let Some(n) = crate::key::numeric_integer(value)? {
                return number(&Bson::Int64(n), out);
            }
            decimal::encode(v, out)?
        }
        _ => unreachable!(),
    };
    if negative {
        out[start] = 82 - out[start];
        for byte in &mut out[start + 1..] {
            *byte = !*byte;
        }
    }
    Ok(())
}
