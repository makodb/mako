//! A retained lookup table keeps its rows in input order. The hash buckets
//! contain only row positions, so matching rows share the original values.
use super::*;
use bson::{Bson, Document};
use std::collections::HashMap;

#[derive(Default)]
pub(super) struct Table {
    rows: Vec<Value>,
    buckets: HashMap<Vec<u8>, Vec<usize>>,
    check: Vec<usize>,
}

fn key(value: &Bson) -> Option<Vec<u8>> {
    // Arrays require traversal, and objects or very long strings can make
    // the index as large as the input. Leave them to the normal matcher.
    if matches!(
        value,
        Bson::Array(_) | Bson::Document(_) | Bson::RegularExpression(_) | Bson::Undefined
    ) || crate::codec::value_size(value).ok()? > 1024
    {
        return None;
    }
    let key = crate::collation::key(value).ok()?;
    (key.len() <= 1024).then_some(key)
}

fn field_key(mut row: &Document, path: &[&[u8]]) -> Option<Vec<u8>> {
    for (i, part) in path.iter().enumerate() {
        let value = row.get(part).unwrap_or(&Bson::Null);
        if i + 1 == path.len() {
            return key(value);
        }
        match value {
            Bson::Document(child) => row = child,
            Bson::Array(_) => return None,
            _ => return key(&Bson::Null),
        }
    }
    None
}

pub(super) fn probes(values: &[Bson]) -> Option<Vec<Vec<u8>>> {
    if values.len() > 256 {
        return None;
    }
    values.iter().map(key).collect()
}

impl Table {
    pub(super) fn build(
        tx: &mut DocumentTransaction<'_>,
        database: &str,
        collection: &str,
        field: &FieldName,
    ) -> Result<Self> {
        let mut table = Self::default();
        let path = field.as_bytes().split(|b| *b == b'.').collect::<Vec<_>>();
        tx.visit_documents_after(
            database,
            collection,
            None,
            ScanOrder::Natural(false).into(),
            |_, doc| {
                let pos = table.rows.len();
                if let Some(key) = field_key(&doc, &path) {
                    table.buckets.entry(key).or_default().push(pos);
                } else {
                    table.check.push(pos);
                }
                table.rows.push(Value::from_document(doc)?);
                Ok(true)
            },
        )?;
        Ok(table)
    }

    pub(super) fn probe(&self, keys: Option<Vec<Vec<u8>>>, query: &Query) -> Result<Vec<Value>> {
        let mut output = Vec::new();
        let mut test = |row: &Value| -> Result<()> {
            crate::session_cache::check_interrupt()?;
            if query.matches(row)? {
                output.push(row.clone());
            }
            Ok(())
        };
        if let Some(mut keys) = keys {
            keys.sort_unstable();
            keys.dedup();
            let mut positions = self.check.clone();
            for key in keys {
                if let Some(found) = self.buckets.get(&key) {
                    positions.extend_from_slice(found);
                }
            }
            // A row belongs to one bucket or the residual list. Sorting
            // positions restores the same order as a foreign collection scan.
            positions.sort_unstable();
            for i in positions {
                test(&self.rows[i])?;
            }
        } else {
            for row in &self.rows {
                test(row)?;
            }
        }
        Ok(output)
    }
}
