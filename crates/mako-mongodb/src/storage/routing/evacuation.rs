//! Verified range copies for manual moves and automatic evacuation.
//! Publication is conditional on the exact image that was copied.
use super::*;
use crate::{codec, router::chunk::ChunkMap};

pub(crate) struct Plan {
    map: ChunkMap,
    owner: String,
    image: Image,
}

mod image;
use image::ready_indexes;
pub(crate) use image::Image;

fn changed() -> Error {
    Error::new(
        117,
        "ConflictingOperationInProgress",
        "Range changed during evacuation",
    )
}

impl Plan {
    pub(crate) fn image(&self) -> Result<Document> {
        self.image.document()
    }
}

impl Store {
    /// A backup can start during a copy. Abandon this round instead of
    /// waiting for fsyncUnlock with the donor's placement gate held.
    pub(crate) fn evacuation_write(
        &self,
        worker: &mut Worker,
        apply: impl FnOnce(&mut DocumentTransaction<'_>) -> Result<()>,
    ) -> Result<()> {
        self.database.check_worker(worker)?;
        let mut gate = self.lock_catalog()?;
        if !self.diagnostic_write_allowed()? {
            return Err(changed());
        }
        self.transaction_under_gate(worker, &mut gate, apply)
    }
}

impl DocumentTransaction<'_> {
    pub(crate) fn evacuation(&mut self, local: &str, peer: &str) -> Result<Option<Plan>> {
        if self
            .config_shard()?
            .is_none_or(|s| s.get_bool("draining") != Ok(true))
            || !self.balancing()?
        {
            return Ok(None);
        }
        self.config_donor(local, Some(peer))?;
        let shard = self
            .registered_shards()?
            .into_iter()
            .find(|s| s.get_str("host") == Ok(peer))
            .ok_or_else(invalid)?;
        let owner = shard.get_str("_id").map_err(|_| invalid())?;
        for row in self.routing_rows("collections", |r| {
            r.get_document("key") == Ok(&doc! {"_id":1})
                && r.get_bool("unsplittable") != Ok(true)
                && r.get_bool("noBalance") != Ok(true)
                && r.get_bool("permitMigrations") != Ok(false)
                && r.get_bool("defragmentCollection") != Ok(true)
                && !r.contains_key("reshardingFields")
        })? {
            let ns = row.get_str("_id").map_err(|_| invalid())?.to_owned();
            let (db, coll) = ns.split_once('.').ok_or_else(invalid)?;
            let chunks = self.routing_chunks(&row)?;
            if chunks.len() != 1
                || chunks[0].get_str("shard") != Ok("config")
                || chunks[0].get_bool("jumbo") == Ok(true)
                || !self.zones(&ns)?.is_empty()
            {
                continue;
            }
            let map = ChunkMap::from_sorted(row, chunks)?;
            partition::validate(&map)?;
            let source = movement::Source {
                db,
                coll,
                owner,
                peer,
            };
            // Ineligible or oversized collections must not starve later
            // namespaces. Other errors indicate a broken snapshot or store.
            let meta = match self.ordinary_source(&source) {
                Err(e) if e.code == 115 => continue,
                result => result?,
            };
            let uuid = meta.uuid;
            if uuid.bytes() != round::uuid(&map.row)? {
                return Err(invalid());
            }
            let rows = match self.bounded_rows(db, coll) {
                Err(e) if e.code == 115 => continue,
                result => result?,
            };
            let image = match Image::transfer(&ns, &meta, Vec::new(), rows) {
                Err(e) if e.code == 115 => continue,
                result => result?,
            };
            return Ok(Some(Plan {
                map,
                owner: owner.into(),
                image,
            }));
        }
        Ok(None)
    }

    /// Do not adopt an unrelated collection or overwrite a partial copy.
    /// An identical durable copy can be acknowledged again after a lost reply.
    pub(crate) fn receive_evacuation(&mut self, image: &Image) -> Result<()> {
        let (db, coll) = image.ns.split_once('.').ok_or_else(invalid)?;
        self.writable_namespace(db, coll)?;
        let fresh = self.lookup_collection(db, coll)?.is_none();
        if fresh {
            if !image.previous.is_empty() {
                return Err(changed());
            }
            let mut start = vec![0];
            while let Some(database) = self.next_catalog_database(&start)? {
                if self.uuid_name(&database, image.uuid)?.is_some() {
                    return Err(changed());
                }
                start = prefix_successor(&catalog_prefix(&database)?);
            }
            let meta = self
                .metadata_with_identity(db, coll, true, false, Some(image.uuid))?
                .ok_or_else(invalid)?;
            if meta.uuid != image.uuid {
                return Err(changed());
            }
            self.create_empty_indexes(db, coll, &image.indexes)?;
        }
        let meta = self.lookup_collection(db, coll)?.ok_or_else(changed)?;
        if meta.uuid != image.uuid || !meta.options.is_empty() || meta.identifier_version != 2 {
            return Err(changed());
        }
        if ready_indexes(&meta).as_ref() != Some(&image.indexes) {
            if image.previous.is_empty() {
                return Err(changed());
            }
            return Err(Error::new(
                27,
                "IndexNotFound",
                "Recipient indexes do not match the source",
            ));
        }
        let incoming = |tx: &mut Self| -> Result<Vec<Vec<u8>>> {
            let mut rows = Vec::new();
            for raw in tx.bounded_rows(db, coll)? {
                if image.previous.is_empty() || !image.already_owned(&codec::decode(&raw)?)? {
                    rows.push(raw);
                }
            }
            Ok(rows)
        };
        if !fresh {
            let existing = incoming(self)?;
            if existing == image.rows {
                return Ok(());
            }
            if !existing.is_empty() || image.previous.is_empty() {
                return Err(changed());
            }
        }
        for raw in &image.rows {
            self.insert(db, coll, &codec::decode(raw)?)?;
        }
        if incoming(self)? != image.rows {
            return Err(changed());
        }
        Ok(())
    }

    pub(crate) fn publish_evacuation(
        &mut self,
        local: &str,
        peer: &str,
        plan: &Plan,
        delay_ms: i64,
    ) -> Result<()> {
        let mut fresh = self.evacuation(local, peer)?.ok_or_else(changed)?;
        if fresh.map.row != plan.map.row
            || fresh.map.chunks != plan.map.chunks
            || fresh.owner != plan.owner
            || fresh.image != plan.image
        {
            return Err(changed());
        }
        let ns = &plan.image.ns;
        let (db, coll) = ns.split_once('.').ok_or_else(invalid)?;
        let meta = self.lookup_collection(db, coll)?.ok_or_else(changed)?;
        let at = self.clock.timestamp()?;
        let major = fresh.map.version.time.checked_add(1).ok_or_else(invalid)?;
        let chunk = &mut fresh.map.chunks[0];
        chunk.insert("shard", &plan.owner);
        chunk.insert(
            "lastmod",
            Timestamp {
                time: major,
                increment: 0,
            },
        );
        chunk.insert("onCurrentShardSince", at);
        chunk
            .get_array_mut("history")
            .map_err(|_| invalid())?
            .insert(
                0,
                Bson::Document(doc! {"validAfter":at,"shard":&plan.owner}),
            );
        self.update_routing_row("chunks", chunk)?;
        self.record_owner(ns, plan.map.row.get("uuid"), at, Some(&plan.owner))?;
        let due = bson::DateTime::now()
            .timestamp_millis()
            .checked_add(delay_ms)
            .ok_or_else(invalid)?;
        self.defer_retirement(&meta, due)?;
        self.detach_physical(db, coll, &meta)
    }
}

#[cfg(test)]
mod tests;
