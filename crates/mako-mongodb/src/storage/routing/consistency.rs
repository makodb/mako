//! Audit a committed snapshot of the config shard. Do not use ChunkMap
//! here: normal routing assumes coverage and rejects malformed ranges,
//! whereas this command must identify and return inconsistent rows.
use super::*;
use crate::{
    catalog::{Snapshot, SnapshotWriter},
    compare::compare_documents as compare,
    router::collection::{bound, hashed},
};

struct Audit<'a> {
    ns: &'a str,
    uuid: &'a Bson,
    key: &'a Document,
    output: &'a mut SnapshotWriter,
}

impl Audit<'_> {
    fn report(&mut self, kind: &str, message: &str, details: Document) -> Result<()> {
        let mut fields = doc! {"namespace":self.ns};
        fields.extend(details);
        self.output
            .push(&doc! {"type":kind,"description":message,"details":fields})
    }

    fn tracked(&mut self, chunks: usize) -> Result<()> {
        if !sharded::id_key(self.key) {
            self.report(
                "TrackedUnshardedCollectionHasInvalidKey",
                "Found tracked unsharded collection with invalid shard-key",
                doc! {"uuid":self.uuid,"shardKey":self.key},
            )?;
        }
        if chunks > 1 {
            self.report(
                "TrackedUnshardedCollectionHasMultipleChunks",
                "Found tracked unsharded collection with more than one chunks",
                doc! {"uuid":self.uuid,"numChunks":chunks as i64},
            )?;
        }
        Ok(())
    }

    fn ranges(&mut self, rows: &mut [Document], zones: bool) -> Result<()> {
        let mut error = None;
        rows.sort_by(|a, b| {
            crate::compare::compare(
                a.get("min").unwrap_or(&Bson::Null),
                b.get("min").unwrap_or(&Bson::Null),
            )
            .unwrap_or_else(|e| {
                error = Some(e);
                std::cmp::Ordering::Equal
            })
        });
        if let Some(e) = error {
            return Err(e);
        }
        // Track every still-open range and the furthest covered endpoint.
        // A nested chunk cannot shorten coverage or hide another overlap.
        let mut active: Vec<(&Document, &Document)> = Vec::new();
        let mut furthest: Option<(&Document, &Document)> = None;
        let mut malformed = false;
        for row in rows.iter() {
            crate::session_cache::check_interrupt()?;
            let bound_for = |field: &str| {
                row.get_document(field)
                    .ok()
                    .filter(|m| m.keys().eq(self.key.keys()))
            };
            let (Some(lo), Some(hi)) = (bound_for("min"), bound_for("max")) else {
                if zones {
                    self.report(
                        "CorruptedZoneShardKey",
                        "Found zone with a shard key pattern violation",
                        doc! {"collectionUUID":self.uuid,"zone":row,"shardKeyPattern":self.key},
                    )?;
                } else {
                    self.report(
                        "CorruptedChunkShardKey",
                        "Found chunk with a shard key pattern violation",
                        doc! {"collectionUUID":self.uuid,"chunk":row,"shardKeyPattern":self.key},
                    )?;
                }
                malformed = true;
                continue;
            };
            let mut i = 0;
            while i < active.len() {
                crate::session_cache::check_interrupt()?;
                let (other, end) = active[i];
                if !compare(end, lo)?.is_gt() {
                    active.swap_remove(i);
                    continue;
                }
                if zones {
                    self.report(
                        "ZonesRangeOverlap",
                        "Found two overlapping zones",
                        doc! {"collectionUUID":self.uuid,"zoneA":other,"zoneB":row},
                    )?;
                } else {
                    self.report(
                        "RoutingTableRangeOverlap",
                        "Found two overlapping chunks",
                        doc! {"collectionUUID":self.uuid,"chunkA":other,"chunkB":row},
                    )?;
                }
                i += 1;
            }
            active.push((row, hi));
            if let Some((previous, end)) = furthest {
                if !zones && !malformed && compare(end, lo)?.is_lt() {
                    self.report(
                        "RoutingTableRangeGap",
                        "Found a gap between two consecutive chunks",
                        doc! {"collectionUUID":self.uuid,"chunkA":previous,"chunkB":row},
                    )?;
                }
                if !compare(end, hi)?.is_lt() {
                    continue;
                }
            }
            furthest = Some((row, hi));
        }
        if zones || malformed {
            return Ok(());
        }
        let Some(first) = rows.first() else {
            return self.report(
                "MissingRoutingTable",
                "There is a sharded collection without routing table",
                doc! {"collectionUUID":self.uuid},
            );
        };
        if let Ok(min) = first.get_document("min") {
            let global = bound(self.key, Bson::MinKey);
            if !compare(min, &global)?.is_eq() {
                self.report(
                    "RoutingTableMissingMinKey",
                    "Routing table has a gap because first chunk does not start from MinKey",
                    doc! {"collectionUUID":self.uuid,"minKeyObj":min,"globalMin":global},
                )?;
            }
        }
        if let Some((_, max)) = furthest {
            let global = bound(self.key, Bson::MaxKey);
            if !compare(max, &global)?.is_eq() {
                self.report(
                    "RoutingTableMissingMaxKey",
                    "Routing table has a gap because last chunk boundary does not reach MaxKey",
                    doc! {"collectionUUID":self.uuid,"maxKeyObj":max,"globalMax":global},
                )?;
            }
        }
        Ok(())
    }

    fn local(&mut self, tx: &mut DocumentTransaction<'_>, row: &Document) -> Result<()> {
        let (db, name) = self.ns.split_once('.').ok_or_else(invalid)?;
        let Some(meta) = tx.catalog_entry(db, name)? else {
            return self.report(
                "MissingLocalCollection",
                "Collection registered on the sharding catalog not found on the given shards",
                doc! {"uuid":self.uuid,"shard":"config"},
            );
        };
        if Bson::from(meta.uuid) != *self.uuid {
            self.report(
                "CollectionUUIDMismatch",
                "Found collection on non primary shard with mismatching UUID",
                doc! {"shard":"config","localUUID":meta.uuid,"uuid":self.uuid},
            )?;
        }
        let local = meta.collation();
        let expected = row.get_document("defaultCollation").ok();
        if local != expected {
            let options = |value: Option<&Document>| {
                value.map_or_else(Document::new, |v| doc! {"collation":v})
            };
            self.report("CollectionOptionsMismatch","Found collection with mismatching options across shards and/or config server",doc!{"options":[{"options":options(local),"shards":["config"]},{"options":options(expected),"shards":["config"]}]})?;
        }
        // An _id index is implicit and MongoDB 8 allows dropping the index
        // of a hashed shard key. All other keys need a usable prefix.
        if sharded::id_key(self.key) || hashed(self.key) {
            return Ok(());
        }
        for index in &meta.indexes {
            if tx.compatible_index(index, self.key)? {
                return Ok(());
            }
        }
        self.report(
            "MissingShardKeyIndex",
            "Found sharded collection without a shard key index",
            doc! {"shard":"config","shardKey":self.key},
        )
    }
}

impl DocumentTransaction<'_> {
    pub(crate) fn check_routing_catalog(
        &mut self,
        db: &str,
        collection: Option<&str>,
        _check_indexes: bool,
    ) -> Result<Snapshot> {
        let _binary = crate::collation::Collation::default().enter();
        self.database_version(db)?;
        let mut out = SnapshotWriter::new()?;
        let physical = if let Some(name) = collection {
            if self.physical_bucket_exists(db, name)? {
                Some(format!("{}{name}", crate::timeseries::PREFIX))
            } else {
                Some(name.to_owned())
            }
        } else {
            None
        };
        let rows = self.routing_rows("collections", |row| {
            row.get_str("_id")
                .ok()
                .and_then(|ns| ns.split_once('.'))
                .is_some_and(|(database, name)| {
                    (db == "admin" || db == database)
                        && physical.as_deref().is_none_or(|target| target == name)
                })
        })?;
        if rows.is_empty() {
            return out.finish();
        }
        let mut chunks: BTreeMap<[u8; 16], Vec<Document>> = BTreeMap::new();
        let mut zones: BTreeMap<String, Vec<Document>> = BTreeMap::new();
        for row in &rows {
            chunks.entry(identifier(row)?).or_default();
            zones
                .entry(row.get_str("_id").map_err(|_| invalid())?.to_owned())
                .or_default();
        }
        // Group each catalog once. A cluster-wide check should scan the
        // range table once even if every database has hundreds of namespaces.
        for chunk in self.routing_rows("chunks", |c| {
            identifier(c).is_ok_and(|uuid| chunks.contains_key(&uuid))
        })? {
            chunks
                .get_mut(&identifier(&chunk)?)
                .ok_or_else(invalid)?
                .push(chunk);
        }
        for zone in self.routing_rows("tags", |row| {
            row.get_str("ns").is_ok_and(|ns| zones.contains_key(ns))
        })? {
            zones
                .get_mut(zone.get_str("ns").map_err(|_| invalid())?)
                .ok_or_else(invalid)?
                .push(zone);
        }
        for row in &rows {
            crate::session_cache::check_interrupt()?;
            let ns = row.get_str("_id").map_err(|_| invalid())?;
            let mut audit = Audit {
                ns,
                uuid: row.get("uuid").ok_or_else(invalid)?,
                key: row.get_document("key").map_err(|_| invalid())?,
                output: &mut out,
            };
            let bounds = chunks.get_mut(&identifier(row)?).ok_or_else(invalid)?;
            if row.get_bool("unsplittable") == Ok(true) {
                audit.tracked(bounds.len())?;
            }
            audit.ranges(bounds, false)?;
            audit.ranges(zones.get_mut(ns).ok_or_else(invalid)?, true)?;
            // checkIndexes requests additional comparisons across shards.
            // Here a shard has no peer, but checking the local shard-key
            // index is always required, even with checkIndexes disabled.
            if bounds.iter().any(|c| c.get_str("shard") == Ok("config")) {
                audit.local(self, row)?;
            }
        }
        out.finish()
    }
}

fn identifier(row: &Document) -> Result<[u8; 16]> {
    crate::session::uuid("uuid", row.get("uuid").ok_or_else(invalid)?)
}
