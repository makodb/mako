//! Owned merge heads with a bounded encoded-row cache and reusable disk slots.
//! Each branch has at most one live head. Reusing its slot bounds disk growth
//! by branch count and maximum document size, rather than total scanned rows.
use crate::error::{Error, Result};
use bson::Document;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};

pub(crate) enum Row {
    Memory(Box<[u8]>),
    Disk { offset: u64, length: usize },
}

pub(crate) struct Rows {
    memory: usize,
    limit: usize,
    file: Option<File>,
}

impl Rows {
    pub fn new() -> Self {
        Self {
            memory: 0,
            limit: 8 * 1024 * 1024,
            file: None,
        }
    }

    pub fn push(&mut self, slot: usize, document: &Document) -> Result<Row> {
        let bytes = crate::codec::encode(document).map_err(invalid)?;
        if bytes.len() > crate::expression::MAX_RESULT_BYTES {
            return Err(invalid("merge head exceeds maximum document size"));
        }
        if bytes.len() <= self.limit.saturating_sub(self.memory) {
            self.memory += bytes.len();
            return Ok(Row::Memory(bytes.into_boxed_slice()));
        }
        let offset = u64::try_from(slot)
            .ok()
            .and_then(|slot| slot.checked_mul(crate::expression::MAX_RESULT_BYTES as u64))
            .ok_or_else(|| invalid("merge slot offset overflow"))?;
        if self.file.is_none() {
            self.file = Some(tempfile::tempfile().map_err(invalid)?);
        }
        let file = self.file.as_mut().unwrap();
        file.seek(SeekFrom::Start(offset)).map_err(invalid)?;
        file.write_all(&bytes).map_err(invalid)?;
        Ok(Row::Disk {
            offset,
            length: bytes.len(),
        })
    }

    pub fn take(&mut self, row: Row) -> Result<Document> {
        let bytes = match row {
            Row::Memory(bytes) => {
                self.memory -= bytes.len();
                bytes
            }
            Row::Disk { offset, length } => {
                let file = self.file.as_mut().expect("spilled row owns its file");
                file.seek(SeekFrom::Start(offset)).map_err(invalid)?;
                let mut bytes = vec![0; length];
                file.read_exact(&mut bytes).map_err(invalid)?;
                bytes.into_boxed_slice()
            }
        };
        crate::codec::decode(&bytes).map_err(invalid)
    }
}

fn invalid(error: impl std::fmt::Display) -> Error {
    Error::new(1, "InternalError", format!("merge head storage: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use bson::doc;

    #[test]
    fn maximum_generated_identifier_rows_do_not_overlap_spill_slots() {
        let mut document = doc! { "_id": bson::oid::ObjectId::new(), "payload": "" };
        let overhead = crate::codec::encode(&document).unwrap().len();
        document.insert(
            "payload",
            "x".repeat(crate::insert::MAX_STORED_BYTES - overhead),
        );
        let mut rows = Rows::new();
        let first = rows.push(0, &document).unwrap();
        document.insert("_id", bson::oid::ObjectId::new());
        let second = rows.push(1, &document).unwrap();
        assert!(matches!(&first, Row::Disk { .. }));
        assert!(matches!(&second, Row::Disk { .. }));
        assert_eq!(rows.take(second).unwrap(), document);
        let original = rows.take(first).unwrap();
        assert_ne!(original.get("_id"), document.get("_id"));
        assert_eq!(original.get("payload"), document.get("payload"));
    }

    #[test]
    fn heads_keep_exact_values_with_bounded_memory_and_reused_disk_slots() {
        let mut rows = Rows::new();
        rows.limit = 128;
        let small = doc! {"_id": 1, "value": "old"};
        let first = rows.push(0, &small).unwrap();
        let original = doc! {"_id": 2, "value": "x".repeat(4096)};
        let second = rows.push(1, &original).unwrap();
        let third = rows
            .push(2, &doc! {"_id": 3, "value": "y".repeat(4096)})
            .unwrap();
        let length = rows.file.as_ref().unwrap().metadata().unwrap().len();
        assert_eq!(rows.take(second).unwrap(), original);
        for n in 0..100 {
            let document = doc! {"_id": 2, "value": "z".repeat(2048), "n": n};
            let head = rows.push(1, &document).unwrap();
            assert_eq!(rows.take(head).unwrap(), document);
            assert!(rows.memory <= rows.limit);
            assert_eq!(
                rows.file.as_ref().unwrap().metadata().unwrap().len(),
                length
            );
        }
        assert_eq!(rows.take(first).unwrap(), small);
        assert_eq!(rows.take(third).unwrap().get_i32("_id"), Ok(3));
        assert_eq!(rows.memory, 0);
        let head = rows.push(0, &small).unwrap();
        assert!(matches!(&head, Row::Memory(_)));
        assert_eq!(rows.take(head).unwrap(), small);
    }
}
