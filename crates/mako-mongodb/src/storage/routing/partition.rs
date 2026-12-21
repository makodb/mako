//! Data and catalog changes for a single range on a paired member.
//! Each map must cover the _id space with a contiguous partition.
use super::movement::{Copy, Source};
use super::*;
use crate::{codec, router::chunk::ChunkMap};

pub(crate) struct Distributed {
    map: ChunkMap,
    pub address: String,
}

fn unsupported() -> Error {
    Error::unsupported(
        "Expected one paired transfer of an integer _id range with balancing disabled",
    )
}

fn validate(map: &ChunkMap) -> Result<()> {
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
    pub(crate) fn remote(&self, id: &Bson) -> Result<bool> {
        let i = locate(&self.map, id)?;
        Ok(self.map.chunks[i].get_str("shard").map_err(|_| invalid())? != "config")
    }
}

pub(crate) struct Migration {
    pub copy: Copy,
    pub map: ChunkMap,
    index: usize,
}

impl DocumentTransaction<'_> {
    pub(crate) fn distributed(&mut self, db: &str, coll: &str) -> Result<Option<Distributed>> {
        let Some(row) = self.sharded_entry(db, coll)? else {
            return Ok(None);
        };
        let chunks = self.routing_chunks(&row)?;
        let mut owner = None;
        for chunk in &chunks {
            let name = chunk.get_str("shard").map_err(|_| invalid())?;
            if name != "config" && owner.replace(name).is_some_and(|prev| prev != name) {
                return Err(invalid());
            }
        }
        let Some(owner) = owner else { return Ok(None) };
        let peer = self
            .get("config", "shards", &Bson::String(owner.into()))?
            .ok_or_else(invalid)?;
        let address = peer.get_str("host").map_err(|_| invalid())?.to_owned();
        let map = ChunkMap::from_sorted(row, chunks)?;
        validate(&map)?;
        Ok(Some(Distributed { map, address }))
    }

    pub(crate) fn prepare_range(
        &mut self,
        s: &Source<'_>,
        map: ChunkMap,
        index: usize,
    ) -> Result<Migration> {
        let uuid = self.eligible_source(s)?;
        validate(&map)?;
        replacement::idle(&map.row)?;
        if map.row.get("uuid") != Some(&Bson::from(uuid))
            || self.balancing()?
            || map.chunks.len() < 2
            || index >= map.chunks.len()
            || map
                .chunks
                .iter()
                .any(|c| c.get_str("shard") != Ok("config"))
        {
            return Err(unsupported());
        }
        let mut rows = Vec::new();
        for bytes in self.bounded_rows(s.db, s.coll)? {
            let doc = codec::decode(&bytes)?;
            if locate(&map, doc.get("_id").ok_or_else(invalid)?)? == index {
                rows.push(bytes);
            }
        }
        Ok(Migration {
            copy: Copy { uuid, rows },
            map,
            index,
        })
    }

    pub(crate) fn publish_range(&mut self, s: &Source<'_>, migration: &Migration) -> Result<()> {
        let ns = migration.map.ns()?;
        let current = ChunkMap::load(self, ns, false)?;
        let mut fresh = self.prepare_range(s, current, migration.index)?;
        if fresh.map.row != migration.map.row
            || fresh.map.chunks != migration.map.chunks
            || fresh.copy.rows != migration.copy.rows
        {
            return Err(Error::new(
                117,
                "ConflictingOperationInProgress",
                "Range changed during transfer",
            ));
        }
        for bytes in &fresh.copy.rows {
            let doc = codec::decode(bytes)?;
            if !self.delete(s.db, s.coll, doc.get("_id").ok_or_else(invalid)?)? {
                return Err(invalid());
            }
        }
        let at = self.clock.timestamp()?;
        let major = fresh.map.version.time.checked_add(1).ok_or_else(invalid)?;
        let chunk = &mut fresh.map.chunks[fresh.index];
        chunk.insert("shard", s.owner);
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
            .insert(0, Bson::Document(doc! {"validAfter":at,"shard":s.owner}));
        self.update_routing_row("chunks", chunk)?;
        let remaining = if fresh.index == 0 { 1 } else { 0 };
        let local = &mut fresh.map.chunks[remaining];
        local.insert(
            "lastmod",
            Timestamp {
                time: major,
                increment: 1,
            },
        );
        self.update_routing_row("chunks", local)?;
        self.record_owners(ns, fresh.map.row.get("uuid"), at, vec!["config", s.owner])
    }
}
