//! Shared expression values. Pipeline intermediates can exceed BSON's output
//! limit without allocating another copy of every referenced payload.
use crate::error::{Error, Result};
use bson::{Bson, Document};
use std::{collections::BTreeMap, sync::Arc};

#[derive(Clone)]
pub(crate) struct Value(Arc<Inner>);

struct Inner {
    data: Data,
    bytes: usize,
    memory: usize,
    depth: usize,
}

pub(crate) enum Data {
    Scalar(Bson),
    Array(Vec<Value>),
    Object {
        fields: Vec<(String, Value)>,
        index: BTreeMap<String, usize>,
    },
}

impl Value {
    pub fn from_bson(value: Bson) -> Result<Self> {
        match value {
            Bson::Document(document) => Self::from_document(document),
            Bson::Array(values) => Ok(Self::array(
                values
                    .into_iter()
                    .map(Self::from_bson)
                    .collect::<Result<_>>()?,
            )),
            value => {
                let bytes = crate::expression::value_size(&value)?;
                let depth = bson_depth(&value);
                let memory = scalar_memory(&value, bytes);
                Ok(Self(Arc::new(Inner {
                    data: Data::Scalar(value),
                    bytes,
                    memory,
                    depth,
                })))
            }
        }
    }

    pub fn from_document(document: Document) -> Result<Self> {
        Ok(Self::object(
            document
                .into_iter()
                .map(|(name, value)| Ok((name, Self::from_bson(value)?)))
                .collect::<Result<_>>()?,
        ))
    }

    pub fn object(fields: Vec<(String, Value)>) -> Self {
        let mut bytes = 5usize;
        let mut depth = 1;
        // Object memory uses an estimate; matching every backing BSON/cache
        // layout in the reference remains a resource-audit item.
        let mut memory = 128usize;
        let mut index = BTreeMap::new();
        for (position, (name, value)) in fields.iter().enumerate() {
            bytes = bytes
                .saturating_add(name.len())
                .saturating_add(2)
                .saturating_add(value.bytes());
            depth = depth.max(value.depth().saturating_add(1));
            memory = memory
                .saturating_add(name.len() + 32)
                .saturating_add(value.memory());
            index.insert(name.clone(), position);
        }
        Self(Arc::new(Inner {
            data: Data::Object { fields, index },
            bytes,
            memory,
            depth,
        }))
    }

    pub fn array(values: Vec<Self>) -> Self {
        let mut bytes = 5usize;
        let mut depth = 1;
        // The pinned 64-bit reference counts 56 bytes for an array value and
        // its shared vector, plus the logical sizes of its children.
        let mut memory = 56usize;
        for (index, value) in values.iter().enumerate() {
            bytes = bytes
                .saturating_add(index.to_string().len())
                .saturating_add(2)
                .saturating_add(value.bytes());
            depth = depth.max(value.depth().saturating_add(1));
            memory = memory.saturating_add(value.memory());
        }
        Self(Arc::new(Inner {
            data: Data::Array(values),
            bytes,
            memory,
            depth,
        }))
    }

    pub fn null() -> Self {
        Self(Arc::new(Inner {
            data: Data::Scalar(Bson::Null),
            bytes: 0,
            memory: 16,
            depth: 0,
        }))
    }

    pub fn data(&self) -> &Data {
        &self.0.data
    }
    pub fn bytes(&self) -> usize {
        self.0.bytes
    }
    pub fn memory(&self) -> usize {
        self.0.memory
    }
    pub fn depth(&self) -> usize {
        self.0.depth
    }
    pub fn identity(&self) -> usize {
        Arc::as_ptr(&self.0) as usize
    }

    pub fn get(&self, name: &str) -> Option<&Self> {
        let Data::Object { fields, index } = self.data() else {
            return None;
        };
        Some(&fields[*index.get(name)?].1)
    }

    pub fn fields(&self) -> Option<&[(String, Self)]> {
        match self.data() {
            Data::Object { fields, .. } => Some(fields),
            _ => None,
        }
    }

    pub fn is_nullish(&self) -> bool {
        matches!(self.data(), Data::Scalar(Bson::Null | Bson::Undefined))
    }

    pub fn scalar(&self) -> Option<&Bson> {
        match self.data() {
            Data::Scalar(value) => Some(value),
            _ => None,
        }
    }

    pub fn check_size(&self, limit: Option<usize>) -> Result<()> {
        if limit.is_some_and(|limit| self.bytes() > limit) {
            return Err(Error::new(
                10334,
                "BSONObjectTooLarge",
                "expression output exceeds the BSON result limit",
            ));
        }
        Ok(())
    }

    /// Check the logical size before allocating a serialized representation.
    pub fn materialize(&self, limit: usize) -> Result<Bson> {
        self.check_size(Some(limit))?;
        Ok(match self.data() {
            Data::Scalar(value) => value.clone(),
            Data::Array(values) => Bson::Array(
                values
                    .iter()
                    .map(|value| value.materialize(limit))
                    .collect::<Result<_>>()?,
            ),
            Data::Object { fields, .. } => Bson::Document(
                fields
                    .iter()
                    .map(|(name, value)| Ok((name.clone(), value.materialize(limit)?)))
                    .collect::<Result<_>>()?,
            ),
        })
    }
}

fn scalar_memory(value: &Bson, bytes: usize) -> usize {
    let string = |length| if length <= 13 { 16 } else { 40 + length };
    match value {
        Bson::String(value) | Bson::Symbol(value) | Bson::JavaScriptCode(value) => {
            string(value.len())
        }
        Bson::RegularExpression(value) => string(value.pattern.len() + value.options.len() + 1),
        Bson::Binary(value) => 40 + value.bytes.len(),
        Bson::Decimal128(_) => 48,
        Bson::JavaScriptCodeWithScope(_) | Bson::DbPointer(_) => 80 + bytes,
        _ => 16,
    }
}

// JavaScript scopes remain opaque scalar BSON values, but still contribute
// their container nesting to the final document depth.
fn bson_depth(value: &Bson) -> usize {
    match value {
        Bson::Document(document) => 1 + document.values().map(bson_depth).max().unwrap_or(0),
        Bson::Array(values) => 1 + values.iter().map(bson_depth).max().unwrap_or(0),
        Bson::JavaScriptCodeWithScope(value) => {
            1 + value.scope.values().map(bson_depth).max().unwrap_or(0)
        }
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bson::{doc, spec::BinarySubtype, Binary, JavaScriptCodeWithScope, Regex};

    #[test]
    fn logical_sizes_preserve_bson_types_and_reject_overflow_before_materialization() {
        let document = doc! {
            "array": [1, 2_i64, "é", Bson::Null],
            "regex": Bson::RegularExpression(Regex { pattern: "x".into(), options: "miim".into() }),
            "old_binary": Bson::Binary(Binary { subtype: BinarySubtype::BinaryOld, bytes: vec![0, 1, 2] }),
            "scope": Bson::JavaScriptCodeWithScope(JavaScriptCodeWithScope { code: "x".into(), scope: doc! { "a": [1, { "x": 2 }] } }),
        };
        let value = Value::from_document(document.clone()).unwrap();
        let bytes = crate::codec::encode(&document).unwrap();
        assert_eq!(value.bytes(), bytes.len());
        assert_eq!(value.depth(), 4);
        let Bson::Document(roundtrip) = value.materialize(bytes.len()).unwrap() else {
            panic!()
        };
        assert_eq!(crate::codec::encode(&roundtrip).unwrap(), bytes);
        assert_eq!(value.materialize(bytes.len() - 1).unwrap_err().code, 10334);
        let mut repeated = value;
        for _ in 0..80 {
            repeated = Value::array(vec![repeated.clone(), repeated]);
        }
        assert_eq!(repeated.bytes(), usize::MAX);
        assert_eq!(
            repeated
                .materialize(crate::MAX_BSON_BYTES)
                .unwrap_err()
                .code,
            10334
        );
    }
}
