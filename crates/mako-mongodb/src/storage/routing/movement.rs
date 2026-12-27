//! Unsharded collection movement. The donor remains authoritative until
//! its final image and the recipient's durable image agree byte for byte.
use super::*;
use crate::{codec, router::replacement::OPERATIONS};

pub(super) const COPY_ROWS: usize = 256;
pub(super) const COPY_BYTES: usize = 4 * 1024 * 1024;

pub(crate) struct Source<'a> {
    pub db: &'a str,
    pub coll: &'a str,
    pub owner: &'a str,
    pub peer: &'a str,
}

pub(crate) struct Copy {
    pub uuid: Uuid,
    pub rows: Vec<Vec<u8>>,
}

fn unsupported() -> Error {
    Error::unsupported(
        "Only ordinary untracked collections with a default _id index can move to the paired shard",
    )
}

impl DocumentTransaction<'_> {
    pub(crate) fn foreign_collection(
        &mut self,
        row: &Document,
    ) -> Result<Option<(String, String)>> {
        // A fully evacuated sharded collection can also have a single
        // owner. It still takes precedence over the database primary.
        let unsharded = row.get_bool("unsplittable") == Ok(true);
        let chunks = self.routing_chunks(row)?;
        if unsharded && chunks.len() != 1 {
            return Err(invalid());
        }
        let Some(chunk) = chunks.first() else {
            return Ok(None);
        };
        let name = chunk.get_str("shard").map_err(|_| invalid())?;
        if name == "config" || chunks.iter().any(|row| row.get_str("shard") != Ok(name)) {
            return Ok(None);
        }
        let name = name.to_owned();
        if !unsharded {
            let map = crate::router::chunk::ChunkMap::from_sorted(row.clone(), chunks)?;
            partition::validate(&map)?;
        }
        let shard = self
            .get("config", "shards", &Bson::String(name.clone()))?
            .ok_or_else(invalid)?;
        Ok(Some((
            name,
            shard.get_str("host").map_err(|_| invalid())?.into(),
        )))
    }

    /// An explicitly placed collection takes precedence over
    /// the database primary. An invalid or missing owner is an error.
    pub(crate) fn remote_target(
        &mut self,
        db: &str,
        coll: Option<&str>,
    ) -> Result<Option<(String, bool)>> {
        if let Some(name) = coll {
            if let Some(row) = self.routing_entry(db, name)? {
                return Ok(self
                    .foreign_collection(&row)?
                    .map(|(_, address)| (address, true)));
            }
        }
        Ok(self
            .remote_database(db)?
            .map(|(_, address)| (address, false)))
    }

    pub(crate) fn move_source(&mut self, s: &Source<'_>) -> Result<Uuid> {
        if self.routing_entry(s.db, s.coll)?.is_some() {
            return Err(unsupported());
        }
        self.eligible_source(s)
    }

    fn eligible_source(&mut self, s: &Source<'_>) -> Result<Uuid> {
        let meta = self.ordinary_source(s)?;
        if !meta.indexes.is_empty() {
            return Err(unsupported());
        }
        Ok(meta.uuid)
    }

    pub(super) fn ordinary_source(&mut self, s: &Source<'_>) -> Result<Collection> {
        if matches!(s.db, "config" | "admin" | "local")
            || s.coll.starts_with("system.")
            || s.owner == "config"
            || !self
                .get("config", "databases", &Bson::String(s.db.into()))?
                .is_some_and(|r| r.get_str("primary") == Ok("config"))
            || !self.scan("config", OPERATIONS, None, 1)?.is_empty()
        {
            return Err(unsupported());
        }
        let shard = self
            .get("config", "shards", &Bson::String(s.owner.into()))?
            .filter(|srow| {
                srow.get_str("host") == Ok(s.peer)
                    && srow.get_bool("draining") != Ok(true)
                    && srow.get_i32("state") == Ok(1)
            });
        if shard.is_none() {
            return Err(Error::new(
                70,
                "ShardNotFound",
                format!("Unavailable destination {}", s.owner),
            ));
        }
        let meta = self
            .metadata(s.db, s.coll, false)?
            .ok_or_else(|| Error::new(26, "NamespaceNotFound", "No donor collection"))?;
        if !meta.options.is_empty() || meta.identifier_version != 2 {
            return Err(unsupported());
        }
        Ok(meta)
    }

    pub(crate) fn copy_source(&mut self, s: &Source<'_>, uuid: Uuid) -> Result<Copy> {
        if self.move_source(s)? != uuid {
            return Err(Error::new(
                361,
                "CollectionUUIDMismatch",
                "Donor collection changed",
            ));
        }
        Ok(Copy {
            uuid,
            rows: self.bounded_rows(s.db, s.coll)?,
        })
    }

    pub(crate) fn bounded_rows(&mut self, db: &str, coll: &str) -> Result<Vec<Vec<u8>>> {
        let mut after = None;
        let mut bytes = 0;
        let mut rows = Vec::new();
        while let Some((k, row)) = self.scan(db, coll, after.as_deref(), 1)?.pop() {
            crate::operation::check_wait()?;
            let encoded = codec::encode(&row)?;
            bytes += encoded.len();
            if bytes > COPY_BYTES || rows.len() >= COPY_ROWS {
                return Err(Error::unsupported(
                    "Collection exceeds the paired shard copy limit",
                ));
            }
            rows.push(encoded);
            after = Some(k);
        }
        Ok(rows)
    }

    /// Drop of the local records and publication of their remote owner
    /// commit together. A failed verification leaves the donor intact.
    pub(crate) fn publish_copy(
        &mut self,
        s: &Source<'_>,
        copy: &Copy,
        recipient: Uuid,
    ) -> Result<()> {
        if self.copy_source(s, copy.uuid)?.rows != copy.rows
            || !self.drop_collection(s.db, s.coll)?
        {
            return Err(Error::new(
                117,
                "ConflictingOperationInProgress",
                "Donor changed during collection copy",
            ));
        }
        let at = self.clock.timestamp()?;
        let row = doc! {"_id":format!("{}.{}",s.db,s.coll),"uuid":recipient,
        "lastmodEpoch":ObjectId::new(),"timestamp":at,"lastmod":bson::DateTime::now(),
        "key":{"_id":1},"unsplittable":true,"unique":false,"noBalance":false};
        self.install_owner(
            &row,
            &[doc! {"_id":Bson::MinKey}, doc! {"_id":Bson::MaxKey}],
            0,
            s.owner,
        )
    }
}
