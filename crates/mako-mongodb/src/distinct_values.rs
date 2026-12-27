//! Distinct traverses arrays differently from the query matcher. Numeric path
//! components address an array slot, while other components visit its objects.
use crate::error::{Error, Result};
use bson::{Bson, Document};
use std::collections::BTreeMap;

pub(super) const LIMIT: usize = crate::MAX_BSON_BYTES - 4096;

#[derive(Default)]
pub(super) struct Values {
    values: BTreeMap<Vec<u8>, Bson>,
    size: usize,
    expression: bool,
}

/// A per-row expression returns an intermediate array. Its parent stage
/// enforces the relevant BSON and memory limits, so there is no command
/// reply header or distinct response budget to reserve here.
pub(crate) fn values_at_path(value: &Bson, tail: &[bson::FieldName]) -> Result<Vec<Bson>> {
    let mut result = Values {
        expression: true,
        ..Default::default()
    };
    result.value("", value, tail)?;
    Ok(result.values.into_values().collect())
}

impl Values {
    pub fn insert(&mut self, name: impl AsRef<[u8]>, value: &Bson) -> Result<()> {
        let key = crate::collation::key(value)?;
        if let std::collections::btree_map::Entry::Vacant(entry) = self.values.entry(key) {
            self.size += crate::codec::value_size(value)? + name.as_ref().len() + 2;
            if !self.expression && self.size >= LIMIT {
                return Err(Error::new(
                    17217,
                    "Location17217",
                    "distinct too big, 16mb cap",
                ));
            }
            entry.insert(value.clone());
        }
        Ok(())
    }

    pub fn terminal(&mut self, name: impl AsRef<[u8]>, value: &Bson) -> Result<()> {
        match value {
            Bson::Array(values) => {
                for (index, value) in values.iter().enumerate() {
                    self.insert(index.to_string(), value)?;
                }
                Ok(())
            }
            value => self.insert(name, value),
        }
    }

    pub fn document(&mut self, document: &Document, path: &[bson::FieldName]) -> Result<()> {
        if let Some(value) = document.get(&path[0]) {
            self.value(&path[0], value, &path[1..])?;
        }
        Ok(())
    }

    fn value(
        &mut self,
        name: impl AsRef<[u8]>,
        value: &Bson,
        path: &[bson::FieldName],
    ) -> Result<()> {
        if path.is_empty() {
            return self.terminal(name, value);
        }
        match value {
            Bson::Document(document) => self.document(document, path),
            Bson::Array(values) => {
                let part = &path[0];
                if part.bytes().all(|byte| byte.is_ascii_digit()) {
                    if let Ok(index) = part.parse::<usize>() {
                        if index.to_string() == *part {
                            if let Some(value) = values.get(index) {
                                self.value(part, value, &path[1..])?;
                            }
                        }
                    }
                } else {
                    for value in values {
                        if let Bson::Document(document) = value {
                            self.document(document, path)?;
                        }
                    }
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    pub fn finish(self) -> Result<Vec<Bson>> {
        let values: Vec<_> = self.values.into_values().collect();
        // The reference checks its shared OP_MSG buffer before appending "ok"
        // or the outer BSON terminator: 21 wire bytes plus 17 BSON framing bytes.
        let mut size = 38;
        for (index, value) in values.iter().enumerate() {
            size += crate::codec::value_size(value)? + index.to_string().len() + 2;
        }
        if size >= LIMIT {
            return Err(Error::new(
                31299,
                "Location31299",
                "distinct too big, 16mb cap",
            ));
        }
        Ok(values)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dotted_array_traversal_matches_captured_distinct_bson() {
        let mut count = 0;
        for line in include_str!("../tests/fixtures/distinct_paths.tsv")
            .lines()
            .filter(|line| !line.starts_with('#') && !line.is_empty())
        {
            let (number, text) = line.split_once('\t').unwrap();
            let bytes: Vec<_> = text
                .as_bytes()
                .chunks_exact(2)
                .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
                .collect();
            let fixture = crate::codec::decode(&bytes).unwrap();
            let path = super::super::path(fixture.get_str("key").unwrap()).unwrap();
            let mut values = Values::default();
            for document in fixture.get_array("documents").unwrap() {
                values
                    .document(document.as_document().unwrap(), &path)
                    .unwrap();
            }
            let actual = bson::doc! {"values":values.finish().unwrap(), "ok":1.0};
            assert_eq!(
                crate::codec::encode(&actual).unwrap(),
                crate::codec::encode(fixture.get_document("reply").unwrap()).unwrap(),
                "case {number}"
            );
            count += 1;
        }
        assert_eq!(count, 168);
    }
}
