//! MongoDB BSON Column binary subtype 7. Read at most one scalar per
//! request so sparse, repeated columns do not expand an entire bucket in RAM.
use crate::{
    codec,
    error::{Error, Result},
};
use bson::{spec::BinarySubtype, Binary, Bson};
mod delta;
mod interleaved;
mod pack;
#[cfg(test)]
mod tests;

fn invalid() -> Error {
    Error::bad_value("invalid BSON Column data in time-series bucket")
}

pub(super) fn encode(values: &[Option<&Bson>]) -> Result<Binary> {
    let mut bytes = Vec::new();
    let mut old = None;
    let mut previous = 0;
    let mut deltas = Vec::new();
    let scale = delta::scale(values);
    for value in values {
        let Some(value) = *value else {
            deltas.push(None);
            continue;
        };
        let difference = old.and_then(|old| delta::encode(old, value, &mut previous, scale));
        if let Some(n) = difference.filter(|n| *n < pack::LIMIT) {
            deltas.push(Some(n));
        } else {
            pack::write(
                &deltas,
                if old.is_none() { delta::RAW } else { scale },
                &mut bytes,
            );
            deltas.clear();
            codec::write_column_literal(value, &mut bytes)?;
            previous = 0;
        }
        old = Some(value);
    }
    pack::write(&deltas, scale, &mut bytes);
    bytes.push(0);
    Ok(Binary {
        subtype: BinarySubtype::Column,
        bytes,
    })
}

struct Input {
    bytes: Vec<u8>,
    pos: usize,
}

impl Input {
    fn peek(&self) -> Result<u8> {
        self.bytes.get(self.pos).copied().ok_or_else(invalid)
    }

    fn word(&mut self) -> Result<u64> {
        let bytes = self.bytes.get(self.pos..self.pos + 8).ok_or_else(invalid)?;
        self.pos += 8;
        Ok(u64::from_le_bytes(bytes.try_into().unwrap()))
    }

    fn literal(&mut self) -> Result<Bson> {
        let (value, len) = codec::read_column_literal(&mut self.bytes[self.pos - 4..])?;
        self.pos += len;
        Ok(value)
    }
}

#[derive(Default)]
struct Stream {
    value: Option<Bson>,
    difference: i64,
    decoder: pack::Decoder,
    words: Vec<u64>,
    scale: u8,
}

impl Stream {
    fn from_value(value: Bson) -> Self {
        Self {
            value: Some(value),
            decoder: pack::Decoder::after_literal(),
            ..Self::default()
        }
    }

    fn pending(&self) -> bool {
        !self.words.is_empty() || self.decoder.pending()
    }

    fn read(&mut self, input: &mut Input) -> Result<Option<Bson>> {
        if !self.pending() {
            let control = input.peek()?;
            match control {
                1..=0x1f | 0x7f | 0xff => {
                    let value = input.literal()?;
                    *self = Self::from_value(value.clone());
                    return Ok(Some(value));
                }
                0x80..=0xdf => {
                    self.scale = control & 0xf0;
                    input.pos += 1;
                    // Interleaving switches streams at a control boundary,
                    // never between two packed words under one control.
                    for _ in 0..=(control & 15) {
                        self.words.push(input.word()?);
                    }
                    self.words.reverse();
                }
                _ => return Err(invalid()),
            }
        }
        if !self.decoder.pending() {
            self.decoder.load(self.words.pop().ok_or_else(invalid)?)?;
        }
        let Some(encoded) = self.decoder.pop() else {
            return Ok(None);
        };
        let old = self.value.as_ref().ok_or_else(invalid)?;
        let next = delta::decode(old, encoded, &mut self.difference, self.scale)?;
        self.value = Some(next.clone());
        Ok(Some(next))
    }
}

pub(super) struct Column {
    input: Input,
    stream: Stream,
    shape: Option<interleaved::Shape>,
}

impl Column {
    pub(super) fn new(mut data: Binary) -> Result<Self> {
        if data.subtype != BinarySubtype::Column || data.bytes.last() != Some(&0) {
            return Err(invalid());
        }
        data.bytes.splice(..0, [0; 4]);
        Ok(Self {
            input: Input {
                bytes: data.bytes,
                pos: 4,
            },
            stream: Stream::default(),
            shape: None,
        })
    }

    pub(super) fn read(&mut self) -> Result<Option<Bson>> {
        if self.shape.is_none()
            && !self.stream.pending()
            && matches!(self.input.peek()?, 0xf0..=0xf2)
        {
            self.shape = Some(interleaved::Shape::open(&mut self.input)?);
        }
        if let Some(shape) = &mut self.shape {
            let value = shape.read(&mut self.input)?;
            if !shape.pending() && self.input.peek()? == 0 {
                self.input.pos += 1;
                self.shape = None;
                self.stream = value.clone().map(Stream::from_value).unwrap_or_default();
            }
            return Ok(value);
        }
        self.stream.read(&mut self.input)
    }

    pub(super) fn finished(&self) -> bool {
        self.shape.is_none()
            && !self.stream.pending()
            && self.input.pos + 1 == self.input.bytes.len()
    }
}
