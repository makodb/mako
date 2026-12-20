//! BSON KeyString encoding for resume tokens and dbCheck index digests.
use crate::error::Result;
use bson::{doc, spec::BinarySubtype, Binary, Bson, Document};

fn signed(out: &mut Vec<u8>, positive: u8, negative: u8, bytes: &[u8], sign: bool) {
    if sign {
        out.push(negative);
        out.extend(bytes.iter().map(|b| !b));
    } else {
        out.push(positive);
        out.extend(bytes);
    }
}

pub(crate) fn integer(out: &mut Vec<u8>, n: i64) {
    if n == 0 {
        out.push(0x29);
        return;
    }
    if n == i64::MIN {
        return floating(out, n as f64, 0);
    }
    let value = n.unsigned_abs() << 1;
    let skip = (value.leading_zeros() / 8) as usize;
    signed(
        out,
        0x32 - skip as u8,
        0x20 + skip as u8,
        &value.to_be_bytes()[skip..],
        n < 0,
    );
}

fn floating(out: &mut Vec<u8>, n: f64, continuation: u64) {
    let sign = n.is_sign_negative();
    let abs = n.abs();
    if n.is_nan() {
        out.push(0x1e);
        return;
    }
    if abs >= 9223372036854775808.0 {
        let bits = if n.is_infinite() {
            u64::MAX
        } else {
            (abs.to_bits() << 1) & i64::MAX as u64
        };
        return signed(out, 0x33, 0x1f, &bits.to_be_bytes(), sign);
    }
    if abs.fract() == 0.0 {
        return integer(out, n as i64);
    }
    if abs < 1.0 {
        let bits = if abs >= 2f64.powi(-255) {
            abs.to_bits() << 2
        } else {
            ((abs * 2f64.powi(256)).to_bits() << 1) + (1 << 62)
        };
        return signed(out, 0x2a, 0x28, &(bits | continuation).to_be_bytes(), sign);
    }
    let prefix = ((abs as u64) << 1) | 1;
    let width = prefix.leading_zeros() / 8;
    let fraction = (abs.fract() * 2f64.powi((width * 8) as i32)) as u64;
    let bits = (prefix << (8 * width)) | fraction | continuation;
    signed(
        out,
        0x32 - width as u8,
        0x20 + width as u8,
        &bits.to_be_bytes(),
        sign,
    );
}

fn kind(v: &Bson) -> u8 {
    match v {
        Bson::MinKey => 10,
        Bson::Undefined => 15,
        Bson::Null => 20,
        Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_) | Bson::Decimal128(_) => 30,
        Bson::String(_) | Bson::RawString(_) | Bson::Symbol(_) => 60,
        Bson::Document(_) => 70,
        Bson::Array(_) => 80,
        Bson::Binary(_) => 90,
        Bson::ObjectId(_) => 100,
        Bson::Boolean(_) => 110,
        Bson::DateTime(_) => 120,
        Bson::Timestamp(_) => 130,
        Bson::RegularExpression(_) => 140,
        Bson::DbPointer(_) => 150,
        Bson::JavaScriptCode(_) => 160,
        Bson::JavaScriptCodeWithScope(_) => 170,
        Bson::RawLegacy(_) => 180,
        Bson::MaxKey => 240,
    }
}

fn string(bytes: &mut Vec<u8>, s: &[u8]) {
    for b in s {
        bytes.push(*b);
        if *b == 0 {
            bytes.push(255);
        }
    }
    bytes.push(0);
}

struct Bits {
    index: usize,
    data: Vec<u8>,
}
impl Bits {
    fn push(&mut self, v: bool) {
        if self.index / 8 == self.data.len() {
            self.data.push(0);
        }
        if v {
            self.data[self.index / 8] |= 1 << (self.index % 8);
        }
        self.index += 1;
    }

    fn number(&mut self, tag: u8, count: u8) {
        for i in (0..count).rev() {
            self.push(tag & (1 << i) != 0);
        }
    }

    fn finish(self) -> Option<Binary> {
        if self.data.iter().all(|b| *b == 0) {
            return None;
        }
        let mut encoding = Vec::new();
        let n = self.data.len();
        if n > 127 {
            encoding.push(128);
            encoding.extend((n as u32).to_le_bytes());
        } else if n > 1 || self.data[0] >= 128 {
            encoding.push(128 + n as u8);
        }
        encoding.extend(self.data);
        Some(Binary {
            subtype: BinarySubtype::Generic,
            bytes: encoding,
        })
    }

    fn object(&mut self, bytes: &mut Vec<u8>, doc: &Document) -> Result<()> {
        for (name, v) in doc {
            bytes.push(kind(v));
            bytes.extend(name.as_bytes());
            bytes.push(0);
            self.value(bytes, v)?;
        }
        bytes.push(0);
        Ok(())
    }

    fn value(&mut self, bytes: &mut Vec<u8>, v: &Bson) -> Result<()> {
        match v {
            Bson::Int32(n) => {
                self.number(0, 2);
                integer(bytes, i64::from(*n));
            }
            Bson::Int64(n) => {
                self.number(1, 2);
                integer(bytes, *n);
            }
            Bson::Double(n) => {
                if *n == 0.0 && n.is_sign_negative() {
                    self.number(0x18, 5);
                } else {
                    self.number(2, 2);
                }
                floating(bytes, *n, 0);
            }
            Bson::Decimal128(d) => {
                let value = d.to_string();
                let n = value.parse::<f64>().unwrap_or(f64::NAN);
                self.number(3, 2);
                if n.is_finite() {
                    let raw = u128::from_le_bytes(d.bytes());
                    self.number(((raw >> 113) & 63) as u8, 6);
                }
                if let Ok(i) = value.parse::<i64>() {
                    integer(bytes, i);
                } else {
                    let exact = format!("{n:.40}")
                        .trim_end_matches('0')
                        .trim_end_matches('.')
                        == value;
                    floating(bytes, n, if exact || n.fract() == 0.0 { 0 } else { 2 });
                }
            }
            Bson::Boolean(b) => bytes.push(110 + u8::from(*b)),
            _ => {
                bytes.push(kind(v));
                match v {
                    Bson::Document(doc) => self.object(bytes, doc)?,
                    Bson::Array(values) => {
                        for item in values {
                            self.value(bytes, item)?;
                        }
                        bytes.push(0);
                    }
                    Bson::String(s) | Bson::Symbol(s) => {
                        self.push(matches!(v, Bson::Symbol(_)));
                        string(bytes, s.as_bytes());
                    }
                    Bson::RawString(s) => {
                        self.push(false);
                        string(bytes, s);
                    }
                    Bson::ObjectId(id) => bytes.extend(id.bytes()),
                    Bson::Binary(b) => {
                        if b.bytes.len() < 255 {
                            bytes.push(b.bytes.len() as u8);
                        } else {
                            bytes.push(255);
                            bytes.extend((b.bytes.len() as u32).to_be_bytes());
                        }
                        bytes.push(b.subtype.into());
                        bytes.extend(&b.bytes);
                    }
                    Bson::DateTime(date) => {
                        bytes.extend(((date.timestamp_millis() as u64) ^ (1 << 63)).to_be_bytes())
                    }
                    Bson::Timestamp(t) => {
                        bytes.extend(t.time.to_be_bytes());
                        bytes.extend(t.increment.to_be_bytes());
                    }
                    Bson::RegularExpression(r) => {
                        string(bytes, r.pattern.as_bytes());
                        string(bytes, r.options.as_bytes());
                    }
                    Bson::JavaScriptCode(s) => string(bytes, s.as_bytes()),
                    Bson::JavaScriptCodeWithScope(code) => {
                        string(bytes, code.code.as_bytes());
                        self.object(bytes, &code.scope)?;
                    }
                    Bson::DbPointer(_) | Bson::RawLegacy(_) => {
                        bytes.extend(crate::codec::encode(&doc! {"v":v})?)
                    }
                    _ => (),
                }
            }
        }
        Ok(())
    }
}

/// A secondary-index check hashes each key without its record identifier
/// or type bits, retaining the end discriminator.
pub(crate) fn index_key(pattern: &Document, values: &Document) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut bits = Bits {
        index: 0,
        data: Vec::new(),
    };
    for (direction, value) in pattern.values().zip(values.values()) {
        let from = bytes.len();
        bits.value(&mut bytes, value)?;
        if crate::key::numeric_i32(direction)?.is_some_and(|n| n < 0) {
            for b in &mut bytes[from..] {
                *b = !*b;
            }
        }
    }
    bytes.push(4);
    Ok(bytes)
}

pub(crate) fn identity(bytes: &mut Vec<u8>, doc: &Document) -> Result<Option<Binary>> {
    // Three integers (version, token type and transaction offset) precede
    // the event identifier in the KeyString.
    let mut bits = Bits {
        index: 6,
        data: vec![0],
    };
    bytes.push(70);
    bits.object(bytes, doc)?;
    Ok(bits.finish())
}
