//! Interleaved columns store a reference object followed by one scalar
//! stream per leaf. Each stream reads another control byte only after
//! consuming its pending slots, in reference-field order.
use super::{invalid, Input, Result, Stream};
use bson::{Bson, Document, FieldName};

pub(super) enum Shape {
    Object(Vec<(FieldName, Shape)>),
    Array(Vec<Shape>),
    Scalar(Box<Stream>),
}

impl Shape {
    pub(super) fn open(input: &mut Input) -> Result<Self> {
        let kind = input.peek()?;
        input.pos += 1;
        let raw = input.bytes.get(input.pos..).ok_or_else(invalid)?;
        let length =
            u32::from_le_bytes(raw.get(..4).ok_or_else(invalid)?.try_into().unwrap()) as usize;
        let doc = crate::codec::decode(raw.get(..length).ok_or_else(invalid)?)?;
        input.pos += length;
        let root = if kind == 0xf2 {
            Bson::Array(doc.into_iter().map(|(_, v)| v).collect())
        } else {
            Bson::Document(doc)
        };
        let mut fields = 0;
        let shape = Self::build(root, kind != 0xf0, &mut fields)?;
        if fields == 0 {
            return Err(invalid());
        }
        Ok(shape)
    }

    fn build(value: Bson, arrays: bool, leaves: &mut usize) -> Result<Self> {
        Ok(match value {
            Bson::Document(doc) => Self::Object(
                doc.into_iter()
                    .map(|(key, value)| Ok((key, Self::build(value, arrays, leaves)?)))
                    .collect::<Result<_>>()?,
            ),
            Bson::Array(values) if arrays => Self::Array(
                values
                    .into_iter()
                    .map(|value| Self::build(value, arrays, leaves))
                    .collect::<Result<_>>()?,
            ),
            value => {
                *leaves += 1;
                if *leaves > 100_000 {
                    return Err(invalid());
                }
                Self::Scalar(Box::new(Stream::from_value(value)))
            }
        })
    }

    pub(super) fn pending(&self) -> bool {
        match self {
            Self::Object(fields) => fields.iter().any(|(_, field)| field.pending()),
            Self::Array(values) => values.iter().any(Self::pending),
            Self::Scalar(stream) => stream.pending(),
        }
    }

    pub(super) fn read(&mut self, input: &mut Input) -> Result<Option<Bson>> {
        match self {
            Self::Object(fields) => {
                let mut out = Document::new();
                for (name, child) in fields.iter_mut() {
                    if let Some(value) = child.read(input)? {
                        out.insert(&*name, value);
                    }
                }
                Ok((fields.is_empty() || !out.is_empty()).then_some(Bson::Document(out)))
            }
            Self::Array(values) => {
                let mut out = Vec::new();
                for child in values.iter_mut() {
                    if let Some(value) = child.read(input)? {
                        out.push(value);
                    }
                }
                Ok((values.is_empty() || !out.is_empty()).then_some(Bson::Array(out)))
            }
            Self::Scalar(stream) => stream.read(input),
        }
    }
}
