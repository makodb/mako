//! Placement history is stored with routing metadata. Each change and its
//! history entry commit together, including catalog replacement and rename.
use super::*;
use crate::router::collection::bound;
use std::collections::BTreeMap;

const HISTORY: &str = "placementHistory";
const TASKS: &str = "rangeDeletions";

impl DocumentTransaction<'_> {
    /// Older embedded catalogs have no history collection. Seed their
    /// current placements once, without inventing earlier transitions.
    pub(crate) fn init_history_catalog(&mut self) -> Result<()> {
        self.internal_write(|tx| {
            if tx.catalog_entry("config", TASKS)?.is_none() {
                tx.create_collection("config", TASKS)?;
                tx.create_empty_indexes("config", TASKS, &[
                    doc! {"v":2,"key":{"collectionUuid":1,"range.min":1,"range.max":1},"name":"collectionUuid_1_range.min_1_range.max_1"}
                ])?;
            }
            if tx.catalog_entry("config", HISTORY)?.is_none() {
                tx.create_collection("config", HISTORY)?;
                tx.create_empty_indexes("config", HISTORY, &[
                    doc! {"v":2,"key":{"nss":1,"timestamp":-1},"name":"nss_1_timestamp_-1","unique":true}
                ])?;
                if tx.config_shard()?.is_some() {
                    tx.reset_placement_history()?;
                }
            }
            Ok(())
        })
    }

    pub(super) fn record_placement(
        &mut self,
        ns: &str,
        uuid: Option<&Bson>,
        at: Timestamp,
        present: bool,
    ) -> Result<()> {
        let mut row = doc! {"_id":ObjectId::new(),"nss":ns};
        if let Some(uuid) = uuid {
            row.insert("uuid", uuid);
        }
        row.insert("timestamp", at);
        row.insert("shards", if present { vec!["config"] } else { Vec::new() });
        self.internal_write(|tx| tx.insert("config", HISTORY, &row).map(|_| ()))
    }

    pub(super) fn record_removal(&mut self, row: &Document) -> Result<()> {
        let ns = row.get_str("_id").map_err(|_| invalid())?;
        let id = row.get("uuid").ok_or_else(invalid)?;
        self.record_placement(ns, Some(id), self.clock.timestamp()?, false)
    }

    pub(crate) fn reset_placement_history(&mut self) -> Result<()> {
        // Scan once per table, retaining a single high-water mark for
        // each collection. A chunk repair can be newer than its epoch.
        let mut since = BTreeMap::new();
        let mut after = None;
        loop {
            crate::session_cache::check_interrupt()?;
            let batch = self.scan("config", "chunks", after.as_deref(), 64)?;
            let done = batch.len() < 64;
            for (key, row) in batch {
                if row.get_str("shard") != Ok("config") {
                    return Err(invalid());
                }
                let at = row
                    .get_timestamp("onCurrentShardSince")
                    .map_err(|_| invalid())?;
                let stamp = since.entry(round::uuid(&row)?).or_insert(at);
                if (stamp.time, stamp.increment) < (at.time, at.increment) {
                    *stamp = at;
                }
                after = Some(key);
            }
            if done {
                break;
            }
        }
        self.internal_write(|tx| {
            let mut after = None;
            loop {
                crate::session_cache::check_interrupt()?;
                let batch = tx.scan("config", HISTORY, after.as_deref(), 64)?;
                let done = batch.len() < 64;
                for (key, row) in batch {
                    tx.delete("config", HISTORY, row.get("_id").ok_or_else(invalid)?)?;
                    after = Some(key);
                }
                if done {
                    break;
                }
            }
            Ok(())
        })?;
        for db in self.routing_rows("databases", |_| true)? {
            let name = db.get_str("_id").map_err(|_| invalid())?;
            if db.get_str("primary") != Ok("config") {
                return Err(invalid());
            }
            let stamp = db
                .get_document("version")
                .and_then(|v| v.get_timestamp("timestamp"))
                .map_err(|_| invalid())?;
            self.record_placement(name, None, stamp, true)?;
        }
        for row in self.routing_rows("collections", |_| true)? {
            let stamp = since.remove(&round::uuid(&row)?).ok_or_else(invalid)?;
            self.record_placement(
                row.get_str("_id").map_err(|_| invalid())?,
                row.get("uuid"),
                stamp,
                true,
            )?;
        }
        if !since.is_empty() {
            return Err(invalid());
        }
        // Marker rows bracket the interval for which historical ownership
        // was discarded. The config shard was its only possible owner.
        let active = self.config_shard()?.is_some();
        self.record_placement(
            "",
            None,
            Timestamp {
                time: 0,
                increment: 1,
            },
            active,
        )?;
        self.record_placement("", None, self.clock.timestamp()?, false)
    }

    pub(crate) fn repair_history(&mut self, db: &str, coll: &str, force: bool) -> Result<()> {
        let row = self.routing_entry(db, coll)?.ok_or_else(|| {
            Error::new(
                117,
                "ConflictingOperationInProgress",
                format!("Sharded collection '{db}.{coll}' no longer exists"),
            )
        })?;
        replacement::idle(&row)?;
        let chunks = self.routing_chunks(&row)?;
        let latest = chunks
            .iter()
            .filter_map(|c| c.get_timestamp("lastmod").ok())
            .map(|v| v.time)
            .max()
            .ok_or_else(invalid)?;
        let mut updates = chunks
            .into_iter()
            .filter(|c| force || c.get_bool("historyIsAt40") != Ok(true))
            .peekable();
        if updates.peek().is_none() {
            return Ok(());
        }
        let time = latest
            .checked_add(1)
            .ok_or_else(|| Error::new(15, "Overflow", "chunk version overflow"))?;
        let at = self.clock.timestamp()?;
        for (index, mut chunk) in updates.enumerate() {
            crate::session_cache::check_interrupt()?;
            if chunk.get_str("shard") != Ok("config") {
                return Err(invalid());
            }
            let increment = u32::try_from(index).map_err(|_| invalid())?;
            chunk.insert("lastmod", Timestamp { time, increment });
            chunk.insert("onCurrentShardSince", at);
            chunk.insert("history", vec![doc! {"validAfter":at,"shard":"config"}]);
            chunk.insert("historyIsAt40", true);
            self.update_routing_row("chunks", &chunk)?;
        }
        Ok(())
    }

    pub(crate) fn untrack_collection(&mut self, db: &str, coll: &str) -> Result<Option<String>> {
        self.require_routed_database(db)?;
        let bucket;
        let coll = if !coll.is_empty() && self.logical_bucket(db, coll)?.is_some() {
            bucket = format!("{}{coll}", crate::timeseries::PREFIX);
            &bucket
        } else {
            coll
        };
        let Some(row) = self.routing_entry(db, coll)? else {
            return Ok(None);
        };
        replacement::idle(&row)?;
        if row.get_bool("unsplittable") != Ok(true) {
            return Err(Error::new(
                73,
                "InvalidNamespace",
                format!("Collection {db}.{coll} must not be sharded"),
            ));
        }
        let chunks = self.routing_chunks(&row)?;
        if chunks.len() != 1 || chunks[0].get_str("shard") != Ok("config") {
            return Err(invalid());
        }
        self.record_removal(&row)?;
        self.remove_placement(&row, false)?;
        Ok(Some(format!("{db}.{coll}")))
    }

    /// This topology cannot own a remote range. Verify local coverage
    /// before accepting the command. No deletion task can be generated
    /// for a complete partition on its sole owner, even for empty ranges.
    pub(crate) fn check_owned_ranges(&mut self, db: &str, coll: &str) -> Result<()> {
        self.require_routed_database(db)?;
        if self.view_definition(db, coll)?.is_some() {
            return Err(Error::new(
                166,
                "CommandNotSupportedOnView",
                format!("Namespace {db}.{coll} is a view, not a collection"),
            ));
        }
        let Some(meta) = self.catalog_entry(db, coll)? else {
            return Err(Error::new(
                26,
                "NamespaceNotFound",
                format!("Collection {db}.{coll} does not exist"),
            ));
        };
        let Some(row) = self.routing_entry(db, coll)? else {
            return Ok(());
        };
        replacement::idle(&row)?;
        if round::uuid(&row)? != meta.uuid.bytes() {
            return Err(invalid());
        }
        let key = row.get_document("key").map_err(|_| invalid())?;
        let mut next = bound(key, Bson::MinKey);
        for chunk in self.routing_chunks(&row)? {
            crate::session_cache::check_interrupt()?;
            let lower = chunk.get_document("min").map_err(|_| invalid())?;
            if chunk.get_str("shard") != Ok("config")
                || !crate::compare::compare_documents(&next, lower)?.is_eq()
            {
                return Err(invalid());
            }
            next = chunk.get_document("max").map_err(|_| invalid())?.clone();
            if !next.keys().eq(key.keys()) {
                return Err(invalid());
            }
        }
        if next != bound(key, Bson::MaxKey) {
            return Err(invalid());
        }
        Ok(())
    }
}
