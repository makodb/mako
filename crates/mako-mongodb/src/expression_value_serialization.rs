//! Validate BSON construction without expanding shared value graphs.
use super::{Data, Value};
use crate::error::{Error, Result};
use std::collections::HashMap;

const BUFFER_LIMIT: usize = 125 * 1024 * 1024;

impl Value {
    /// Query-expression cloning streams a value into a dummy field. Its root
    /// object or array starts a fresh recursion count, unlike native lowering.
    pub fn validate_planned_expression(&self) -> Result<()> {
        let mut writer = Writer::new(5);
        writer.append(self, 2, 0)?;
        writer.finish(Some((b"", self)))
    }

    pub fn validate_planned_field(&self) -> Result<()> {
        let mut writer = Writer::new(5);
        writer.append(self, 2, 1)?;
        writer.finish(Some((b"", self)))
    }

    pub fn validate_planned_document(&self) -> Result<()> {
        let mut writer = Writer::new(0);
        writer.append(self, 0, 0)?;
        let first = match self.data() {
            Data::Object { fields, .. } => fields
                .iter()
                .find(|(_, value)| !value.is_missing())
                .map(|(name, value)| (name.as_bytes(), value)),
            Data::Array(values) => values
                .iter()
                .find(|value| !value.is_missing())
                .map(|value| (b"0".as_slice(), value)),
            _ => None,
        };
        writer.finish(first)
    }
}

struct Writer {
    bytes: usize,
    depths: HashMap<usize, usize>,
}

impl Writer {
    fn new(bytes: usize) -> Self {
        Self {
            bytes,
            depths: HashMap::new(),
        }
    }

    fn grow(&mut self, bytes: usize) -> Result<()> {
        self.bytes = self.bytes.saturating_add(bytes);
        if self.bytes > BUFFER_LIMIT {
            Err(Error::new(
                13548,
                "Location13548",
                "planned BSON exceeds the buffer limit",
            ))
        } else {
            Ok(())
        }
    }

    fn append(&mut self, value: &Value, header: usize, depth: usize) -> Result<()> {
        check_depth(depth)?;
        if value.is_missing() {
            return Ok(());
        }
        let nesting = *self
            .depths
            .entry(value.identity())
            .or_insert_with(|| value.serialization_depth());
        let bytes = value.bytes().saturating_add(header);
        if depth.saturating_add(nesting) <= 200 {
            return self.grow(bytes);
        }
        if self.bytes.saturating_add(bytes) <= BUFFER_LIMIT {
            return check_depth(201);
        }
        // Both limits can fail. Walk in serialization order to identify which
        // fails first. Whole valid subtrees remain shared and are skipped above.
        self.grow(header)?;
        match value.data() {
            Data::Object { fields, .. } => {
                self.grow(5)?;
                check_depth(depth + 1)?;
                let cached = value.0.budget.serialized_fields(value);
                for (index, (name, child)) in fields.iter().enumerate() {
                    let header = name.len() + 2;
                    if cached
                        .as_ref()
                        .is_none_or(|indices| indices.contains(&index))
                    {
                        self.append(child, header, depth + 1)?;
                    } else {
                        self.grow(header.saturating_add(child.bytes()))?;
                    }
                }
            }
            Data::Array(values) => {
                self.grow(5)?;
                let mut index = 0usize;
                for child in values {
                    self.append(child, index.to_string().len() + 2, depth + 1)?;
                    index += usize::from(!child.is_missing());
                }
            }
            Data::Scalar(_) => self.grow(value.bytes())?,
            Data::Missing => unreachable!(),
        }
        Ok(())
    }

    fn finish(self, first: Option<(&[u8], &Value)>) -> Result<()> {
        if self.bytes > crate::expression::MAX_RESULT_BYTES {
            Err(crate::wire_bson::oversized_shared(
                self.bytes,
                crate::expression::MAX_RESULT_BYTES,
                first,
            ))
        } else {
            Ok(())
        }
    }
}

fn check_depth(depth: usize) -> Result<()> {
    if depth > 200 {
        Err(Error::new(
            15,
            "Overflow",
            "planned BSON exceeds the nesting limit",
        ))
    } else {
        Ok(())
    }
}
