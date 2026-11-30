//! Persistent collection identity, independent of its current namespace.
use crate::error::{Error, Result};
use bson::{doc, oid::ObjectId, Document, Uuid};
use sha2::{Digest, Sha256};

pub(crate) struct Collection {
    pub id: [u8; 12],
    pub generation: [u8; 12],
    pub uuid: Uuid,
}

impl Collection {
    pub fn new() -> Self {
        Self {
            id: ObjectId::new().bytes(),
            generation: ObjectId::new().bytes(),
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
        Ok(Self {
            id,
            generation,
            uuid,
        })
    }

    pub fn encode(&self) -> Result<Vec<u8>> {
        bson::to_vec(&doc! { "version": 1, "id": ObjectId::from_bytes(self.id),
        "generation": ObjectId::from_bytes(self.generation), "uuid": self.uuid })
        .map_err(|error| Error::new(1, "InternalError", error.to_string()))
    }

    pub fn information(&self, name: &str) -> Document {
        doc! { "name": name, "type": "collection", "options": {},
        "info": { "readOnly": false, "uuid": self.uuid },
        "idIndex": { "v": 2, "key": { "_id": 1 }, "name": "_id_" } }
    }
}
