//! Persistent collection identity, independent of its current namespace.
use crate::error::{Error, Result};
use bson::{doc, oid::ObjectId, Document, Uuid};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};

pub(crate) struct Collection {
    pub id: [u8; 12],
    pub generation: [u8; 12],
    pub database_epoch: [u8; 12],
    pub uuid: Uuid,
}

/// A catalog cursor owns an anonymous file. Retaining a snapshot costs bounded
/// memory, and closing or expiring the cursor also releases its disk space.
pub(crate) struct Snapshot {
    reader: BufReader<File>,
    remaining: usize,
    first: bool,
}

pub(crate) struct SnapshotWriter {
    writer: BufWriter<File>,
    count: usize,
}

impl SnapshotWriter {
    pub fn new() -> Result<Self> {
        Ok(Self {
            writer: BufWriter::new(tempfile::tempfile().map_err(snapshot_io)?),
            count: 0,
        })
    }

    pub fn push(&mut self, document: &Document) -> Result<()> {
        let bytes = crate::codec::encode(document)
            .map_err(|error| Error::new(1, "InternalError", error.to_string()))?;
        if bytes.len() > crate::MAX_BSON_BYTES {
            return Err(Error::new(
                10334,
                "BSONObjectTooLarge",
                "catalog entry exceeds 16 MiB",
            ));
        }
        self.writer.write_all(&bytes).map_err(snapshot_io)?;
        self.count += 1;
        Ok(())
    }

    pub fn finish(self) -> Result<Snapshot> {
        let mut file = self
            .writer
            .into_inner()
            .map_err(|error| snapshot_io(error.into_error()))?;
        file.rewind().map_err(snapshot_io)?;
        Ok(Snapshot {
            reader: BufReader::new(file),
            remaining: self.count,
            first: true,
        })
    }
}

impl Snapshot {
    #[cfg(test)]
    pub fn retained_bytes(&self) -> usize {
        self.reader.capacity()
    }

    pub fn page(&mut self, batch_size: usize) -> Result<(Vec<Document>, bool)> {
        let mut batch = Vec::new();
        let first = std::mem::replace(&mut self.first, false);
        let mut budget = crate::cursor_batch::Budget::catalog(first);
        while batch.len() < batch_size && self.remaining != 0 {
            let mut header = [0; 4];
            self.reader.read_exact(&mut header).map_err(snapshot_io)?;
            let length = i32::from_le_bytes(header);
            if !(5..=crate::MAX_BSON_BYTES as i32).contains(&length) {
                return Err(Error::new(
                    1,
                    "InternalError",
                    "invalid catalog snapshot length",
                ));
            }
            let length = length as usize;
            if !budget.accepts(length) {
                self.reader
                    .seek(SeekFrom::Current(-4))
                    .map_err(snapshot_io)?;
                break;
            }
            let mut encoded = vec![0; length];
            encoded[..4].copy_from_slice(&header);
            self.reader
                .read_exact(&mut encoded[4..])
                .map_err(snapshot_io)?;
            batch.push(
                crate::codec::decode(&encoded)
                    .map_err(|error| Error::new(1, "InternalError", error.to_string()))?,
            );
            self.remaining -= 1;
            budget.push(length);
        }
        Ok((batch, self.remaining != 0))
    }
}

fn snapshot_io(error: std::io::Error) -> Error {
    Error::new(1, "InternalError", format!("catalog snapshot I/O: {error}"))
}

impl Collection {
    pub fn new() -> Self {
        Self {
            id: ObjectId::new().bytes(),
            generation: ObjectId::new().bytes(),
            database_epoch: [0; 12],
            uuid: Uuid::new(),
        }
    }

    pub fn decode(value: &[u8]) -> Result<Self> {
        if let Ok(id) = <[u8; 12]>::try_from(value) {
            // The first storage format used the data identifier as its entire
            // catalog value. Derive a stable UUID until that row is rewritten.
            let mut uuid = [0; 16];
            uuid.copy_from_slice(&Sha256::digest(id)[..16]);
            uuid[6] = (uuid[6] & 15) | 0x40;
            uuid[8] = (uuid[8] & 63) | 0x80;
            return Ok(Self {
                id,
                generation: id,
                database_epoch: [0; 12],
                uuid: Uuid::from_bytes(uuid),
            });
        }
        let invalid = || Error::new(1, "InternalError", "invalid collection catalog record");
        let document: Document = bson::from_slice(value).map_err(|_| invalid())?;
        if document.get_i32("version") != Ok(1) {
            return Err(invalid());
        }
        let id = document.get_object_id("id").map_err(|_| invalid())?.bytes();
        let generation = document
            .get_object_id("generation")
            .map_err(|_| invalid())?
            .bytes();
        let uuid = bson::from_bson(document.get("uuid").ok_or_else(invalid)?.clone())
            .map_err(|_| invalid())?;
        let database_epoch = match document.get("databaseEpoch") {
            None => [0; 12],
            Some(bson::Bson::ObjectId(value)) => value.bytes(),
            _ => return Err(invalid()),
        };
        Ok(Self {
            id,
            generation,
            database_epoch,
            uuid,
        })
    }

    pub fn encode(&self) -> Result<Vec<u8>> {
        bson::to_vec(&doc! { "version": 1, "id": ObjectId::from_bytes(self.id),
        "generation": ObjectId::from_bytes(self.generation), "uuid": self.uuid,
        "databaseEpoch": ObjectId::from_bytes(self.database_epoch) })
        .map_err(|error| Error::new(1, "InternalError", error.to_string()))
    }

    pub fn information(&self, name: &str) -> Document {
        doc! { "name": name, "type": "collection", "options": {},
        "info": { "readOnly": false, "uuid": self.uuid },
        "idIndex": Self::identifier_index_spec() }
    }

    pub fn identifier_index_spec() -> Document {
        doc! { "v": 2, "key": { "_id": 1 }, "name": "_id_" }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_batches_follow_reference_response_overhead() {
        let half = crate::MAX_BSON_BYTES / 2;
        // Captured from 8.0.38 listCollections over three collections whose
        // validators make each catalog entry the specified BSON size. Catalog
        // order is unspecified, so replay the reference's actual entry order.
        let cases = [
            (
                [half - 4; 3],
                usize::MAX,
                vec![(1, true), (1, true), (1, false)],
            ),
            (
                [half - 4, half - 5, half - 5],
                usize::MAX,
                vec![(2, true), (1, false)],
            ),
            ([half - 30; 3], 0, vec![(0, true), (2, true), (1, false)]),
            ([half - 30; 3], 1, vec![(1, true), (2, false)]),
            (
                [half - 30, half - 30, half - 29],
                1,
                vec![(1, true), (1, true), (1, false)],
            ),
        ];
        for (sizes, first, expected) in cases {
            let mut writer = SnapshotWriter::new().unwrap();
            for size in sizes {
                let mut row = bson::doc! {"payload": ""};
                let overhead = crate::codec::encode(&row).unwrap().len();
                row.insert("payload", "x".repeat(size - overhead));
                writer.push(&row).unwrap();
            }
            let mut snapshot = writer.finish().unwrap();
            let mut seen = 0;
            for (index, (count, more)) in expected.into_iter().enumerate() {
                let batch_size = if index == 0 { first } else { usize::MAX };
                let (rows, actual_more) = snapshot.page(batch_size).unwrap();
                assert_eq!((rows.len(), actual_more), (count, more));
                for row in rows {
                    assert_eq!(crate::codec::encode(&row).unwrap().len(), sizes[seen]);
                    seen += 1;
                }
            }
            assert_eq!(seen, sizes.len());
        }
    }
}
