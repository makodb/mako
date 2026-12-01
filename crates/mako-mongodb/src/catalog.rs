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
        let mut bytes = 0;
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
            if bytes + length > crate::MAX_BSON_BYTES {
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
            bytes += length;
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
        "idIndex": { "v": 2, "key": { "_id": 1 }, "name": "_id_" } }
    }
}
