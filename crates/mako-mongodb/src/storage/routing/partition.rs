//! Data and catalog changes for a single range on a paired member.
//! Each map must cover the _id space with a contiguous partition.
use super::*;
use super::{evacuation::Image, movement::Source};
use crate::{codec, compare::compare_documents as compare, router::chunk::ChunkMap};

pub(crate) struct Distributed {
    map: ChunkMap,
    pub address: String,
    pub owner: String,
}

fn unsupported() -> Error {
    Error::unsupported(
        "Expected one paired transfer of an integer _id range with balancing disabled",
    )
}

pub(super) fn validate(map: &ChunkMap) -> Result<()> {
    if map.key()? != &doc! {"_id":1} || map.chunks.is_empty() {
        return Err(unsupported());
    }
    let mut lower = doc! {"_id":Bson::MinKey};
    for i in 0..map.chunks.len() {
        if map.point(i, "min")? != &lower {
            return Err(invalid());
        }
        lower = map.point(i, "max")?.clone();
        if lower.len() != 1
            || !matches!(
                lower.get("_id"),
                Some(Bson::Int32(_) | Bson::Int64(_) | Bson::MaxKey)
            )
        {
            return Err(unsupported());
        }
    }
    if lower != doc! {"_id":Bson::MaxKey} {
        return Err(invalid());
    }
    Ok(())
}

fn locate(map: &ChunkMap, id: &Bson) -> Result<usize> {
    if !matches!(id, Bson::Int32(_) | Bson::Int64(_)) {
        return Err(unsupported());
    }
    map.locate(&doc! {"_id":id})
}

impl Distributed {
    pub(crate) fn uuid(&self) -> Result<Uuid> {
        round::uuid(&self.map.row).map(Uuid::from_bytes)
    }

    pub(crate) fn remote(&self, id: &Bson) -> Result<bool> {
        let i = locate(&self.map, id)?;
        Ok(self.map.chunks[i].get_str("shard").map_err(|_| invalid())? != "config")
    }
}

pub(crate) struct Migration {
    pub copy: Image,
    map: ChunkMap,
    index: usize,
    lower: Document,
    upper: Document,
}

impl DocumentTransaction<'_> {
    pub(crate) fn distributed(&mut self, db: &str, coll: &str) -> Result<Option<Distributed>> {
        let Some(row) = self.sharded_entry(db, coll)? else {
            return Ok(None);
        };
        let chunks = self.routing_chunks(&row)?;
        let mut owner = None;
        let mut local = false;
        for chunk in &chunks {
            let name = chunk.get_str("shard").map_err(|_| invalid())?;
            if name == "config" {
                local = true;
            } else if owner.replace(name).is_some_and(|prev| prev != name) {
                return Err(invalid());
            }
        }
        if !local {
            // A sole remote owner takes the whole command, even when its
            // ranges are still separate. There is no local cursor generation.
            return Ok(None);
        }
        let Some(owner) = owner.map(str::to_owned) else {
            return Ok(None);
        };
        let peer = self
            .get("config", "shards", &Bson::String(owner.clone()))?
            .ok_or_else(invalid)?;
        let address = peer.get_str("host").map_err(|_| invalid())?.to_owned();
        let map = ChunkMap::from_sorted(row, chunks)?;
        validate(&map)?;
        Ok(Some(Distributed {
            map,
            address,
            owner,
        }))
    }

    pub(crate) fn prepare_range(
        &mut self,
        s: &Source<'_>,
        map: ChunkMap,
        index: usize,
    ) -> Result<Migration> {
        let lower = map.point(index, "min")?.clone();
        let upper = map.point(index, "max")?.clone();
        let migration = self.prepare_slice(s, map, index, lower, upper)?;
        // moveChunk requires pre-existing indexes. moveRange can build
        // them when creating the collection on a fresh recipient.
        if migration.copy.needs_initial_indexes() {
            return Err(unsupported());
        }
        Ok(migration)
    }

    /// The bounded copy is below the default range-size threshold. A
    /// missing endpoint can use the containing chunk's edge. Equality
    /// at an exclusive upper bound selects the interval to its left.
    pub(crate) fn prepare_interval(
        &mut self,
        s: &Source<'_>,
        map: ChunkMap,
        minimum: Option<&Document>,
        maximum: Option<&Document>,
    ) -> Result<Migration> {
        validate(&map)?;
        for endpoint in minimum.into_iter().chain(maximum) {
            if endpoint.len() != 1
                || !matches!(endpoint.get("_id"), Some(Bson::Int32(_) | Bson::Int64(_)))
            {
                return Err(unsupported());
            }
        }
        let anchor = minimum
            .or(maximum)
            .ok_or_else(|| Error::bad_value("Expected min or max"))?;
        let mut index = map.locate(anchor)?;
        if minimum.is_none() && compare(map.point(index, "min")?, anchor)?.is_eq() {
            index = index.checked_sub(1).ok_or_else(unsupported)?;
        }
        let lower = minimum.unwrap_or(map.point(index, "min")?).clone();
        let upper = maximum.unwrap_or(map.point(index, "max")?).clone();
        self.prepare_slice(s, map, index, lower, upper)
    }

    fn prepare_slice(
        &mut self,
        s: &Source<'_>,
        map: ChunkMap,
        index: usize,
        lower: Document,
        upper: Document,
    ) -> Result<Migration> {
        // Manual moves ignore the automatic balancer preference. The
        // collection migration barrier applies to both kinds of move.
        // Check before dispatch and again on the publication snapshot.
        if map.row.get_bool("permitMigrations") == Ok(false) {
            return Err(Error::new(
                117,
                "ConflictingOperationInProgress",
                "Migrations are disabled for this collection",
            ));
        }
        let meta = self.ordinary_source(s)?;
        validate(&map)?;
        replacement::idle(&map.row)?;
        if map.row.get("uuid") != Some(&Bson::from(meta.uuid))
            || self.balancing()?
            || index >= map.chunks.len()
            || map.chunks[index].get_str("shard") != Ok("config")
            || !compare(&lower, &upper)?.is_lt()
            || compare(&lower, map.point(index, "min")?)?.is_lt()
            || compare(&upper, map.point(index, "max")?)?.is_gt()
        {
            return Err(unsupported());
        }
        let (previous, rows) = self.range_contents(s, &map, index, &lower, &upper)?;
        Ok(Migration {
            copy: Image::transfer(map.ns()?, &meta, previous, rows)?,
            map,
            index,
            lower,
            upper,
        })
    }

    pub(crate) fn publish_range(
        &mut self,
        s: &Source<'_>,
        migration: &Migration,
        delay_ms: Option<i64>,
    ) -> Result<()> {
        let ns = migration.map.ns()?;
        let current = ChunkMap::load(self, ns, false)?;
        let changed = || {
            Error::new(
                117,
                "ConflictingOperationInProgress",
                "Range changed during transfer",
            )
        };
        if current.row != migration.map.row || current.chunks != migration.map.chunks {
            return Err(changed());
        }
        let mut fresh = self.prepare_slice(
            s,
            current,
            migration.index,
            migration.lower.clone(),
            migration.upper.clone(),
        )?;
        if fresh.copy != migration.copy {
            return Err(changed());
        }
        let mut points = Vec::new();
        if compare(&fresh.lower, fresh.map.point(fresh.index, "min")?)?.is_gt() {
            points.push(fresh.lower.clone());
        }
        if compare(&fresh.upper, fresh.map.point(fresh.index, "max")?)?.is_lt() {
            points.push(fresh.upper.clone());
        }
        if !points.is_empty() {
            self.split_at(&mut fresh.map, fresh.index, &points)?;
            fresh.map = ChunkMap::load(self, ns, false)?;
            fresh.index = fresh.map.locate(&fresh.lower)?;
            if !compare(fresh.map.point(fresh.index, "min")?, &fresh.lower)?.is_eq()
                || !compare(fresh.map.point(fresh.index, "max")?, &fresh.upper)?.is_eq()
            {
                return Err(invalid());
            }
        }
        self.publish_interval(&mut fresh.map, fresh.index, s.owner, &fresh.copy, delay_ms)
    }

    /// Both explicit transfers and the balancer use the same interval
    /// membership test. A recipient can keep only its existing ranges.
    pub(super) fn range_contents(
        &mut self,
        s: &Source<'_>,
        map: &ChunkMap,
        index: usize,
        lower: &Document,
        upper: &Document,
    ) -> Result<(Vec<Document>, Vec<Vec<u8>>)> {
        let mut previous = Vec::new();
        for (i, chunk) in map.chunks.iter().enumerate() {
            match chunk.get_str("shard").map_err(|_| invalid())? {
                "config" => (),
                shard if shard == s.owner => previous.push(doc! {
                    "min":&map.point(i, "min")?["_id"],"max":&map.point(i, "max")?["_id"]
                }),
                _ => return Err(unsupported()),
            }
        }
        let mut rows = Vec::new();
        for bytes in self.bounded_rows(s.db, s.coll)? {
            let doc = codec::decode(&bytes)?;
            let id = doc.get("_id").ok_or_else(invalid)?;
            let key = doc! {"_id":id};
            let position = locate(map, id)?;
            if map.chunks[position].get_str("shard") != Ok("config") {
                return Err(invalid());
            }
            if position == index && !compare(&key, lower)?.is_lt() && compare(&key, upper)?.is_lt()
            {
                rows.push(bytes);
            }
        }
        Ok((previous, rows))
    }

    /// Revalidated ranges change owner in the same transaction as the
    /// removal of their rows from the donor's active indexes. A scheduled
    /// deletion keeps physical BSON accessible to the distribution stage.
    pub(super) fn publish_interval(
        &mut self,
        map: &mut ChunkMap,
        index: usize,
        owner: &str,
        copy: &Image,
        delay_ms: Option<i64>,
    ) -> Result<()> {
        let ns = map.ns()?.to_owned();
        let (db, coll) = ns.split_once('.').ok_or_else(invalid)?;
        let meta = self.lookup_collection(db, coll)?.ok_or_else(invalid)?;
        // Both manual moves and the balancer retire the original image
        // atomically with ownership. None requests synchronous deletion.
        let deadline = delay_ms
            .map(|delay| {
                bson::DateTime::now()
                    .timestamp_millis()
                    .checked_add(delay)
                    .filter(|_| delay >= 0)
                    .ok_or_else(invalid)
            })
            .transpose()?;
        let at = self.clock.timestamp()?;
        let major = map.version.time.checked_add(1).ok_or_else(invalid)?;
        let chunk = map.chunks.get_mut(index).ok_or_else(invalid)?;
        if chunk.get_str("shard") != Ok("config") || meta.uuid.bytes() != round::uuid(&map.row)? {
            return Err(invalid());
        }
        chunk.insert("shard", owner);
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
            .insert(0, Bson::Document(doc! {"validAfter":at,"shard":owner}));
        self.update_routing_row("chunks", chunk)?;
        let Some(local) = map
            .chunks
            .iter_mut()
            .find(|c| c.get_str("shard") == Ok("config"))
        else {
            self.record_owner(&ns, map.row.get("uuid"), at, Some(owner))?;
            if let Some(due) = deadline {
                self.defer_retirement(&meta, due)?;
            } else {
                // Leave only empty trees for the catalog reclaimer. The
                // selected records must be gone before a blocking reply.
                self.delete_moved_rows(db, coll, copy)?;
                self.queue_collection_cleanup(&meta)?;
            }
            return self.detach_physical(db, coll, &meta);
        };
        if let Some(due) = deadline {
            self.retain_interval(&meta, &copy.rows, due)?;
        }
        self.delete_moved_rows(db, coll, copy)?;
        local.insert(
            "lastmod",
            Timestamp {
                time: major,
                increment: 1,
            },
        );
        self.update_routing_row("chunks", local)?;
        self.record_owners(&ns, map.row.get("uuid"), at, vec!["config", owner])
    }

    fn delete_moved_rows(&mut self, db: &str, coll: &str, copy: &Image) -> Result<()> {
        for bytes in &copy.rows {
            let doc = codec::decode(bytes)?;
            if !self.delete(db, coll, doc.get("_id").ok_or_else(invalid)?)? {
                return Err(invalid());
            }
        }
        Ok(())
    }
}
