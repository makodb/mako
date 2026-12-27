//! Collection-specific placement preferences and observed compliance.
use super::*;
use crate::router::{balancing::Change, chunk::ChunkMap};

fn unsharded(message: impl Into<String>) -> Error {
    Error::new(118, "NamespaceNotSharded", message)
}

pub(super) fn max_bytes(row: &Document) -> i64 {
    row.get_i64("maxChunkSizeBytes")
        .unwrap_or(128 * 1024 * 1024)
}

pub(in crate::storage) fn catalog_balancing(row: &Document) -> Document {
    let enabled = row.get_bool("noBalance") != Ok(true);
    let migrations = row.get_bool("permitMigrations") != Ok(false);
    doc! {
        "balancingEnabled": enabled && migrations,
        "balancingEnabledReason": {"enableBalancing": enabled, "allowMigrations": migrations},
        "autoMergingEnabled": row.get_bool("enableAutoMerge") != Ok(false),
        "chunkSize": max_bytes(row) / (1024 * 1024)
    }
}

impl DocumentTransaction<'_> {
    pub(crate) fn collection_balancing(&mut self, change: &Change<'_>) -> Result<Document> {
        let _binary = crate::collation::Collation::default().enter();
        match *change {
            Change::Status { ns } => {
                let (db, name) = ns.split_once('.').ok_or_else(invalid)?;
                let row = self
                    .routing_entry(db, name)?
                    .ok_or_else(|| unsharded("Collection unsharded or undefined"))?;
                if row.get_bool("unsplittable") == Ok(true) {
                    return Err(unsharded(format!("Expected collection {ns} to be sharded")));
                }
                let mut result = doc! {"chunkSize":max_bytes(&row)/(1024*1024),"balancerCompliant":true,"ok":1.0};
                if row.get_bool("defragmentCollection") == Ok(true) {
                    result.insert("balancerCompliant", false);
                    result.insert("firstComplianceViolation", "defragmentingChunks");
                    result.insert("details", doc! {"currentPhase":"none"});
                } else if let Some(reason) = self.placement_violation(&row, ns)? {
                    result.insert("balancerCompliant", false);
                    result.insert("firstComplianceViolation", reason);
                }
                return Ok(result);
            }
            Change::Migrations { ns, allow } => {
                let (db, logical) = ns.split_once('.').unwrap_or((ns, ""));
                self.database_version(db)?;
                if logical.is_empty() {
                    return Err(Error::new(
                        73,
                        "InvalidNamespace",
                        format!("Invalid namespace specified: {ns}"),
                    ));
                }
                let physical;
                let name = if self.physical_bucket_exists(db, logical)? {
                    physical = format!("{}{logical}", crate::timeseries::PREFIX);
                    physical.as_str()
                } else {
                    logical
                };
                let mut row = self.routing_entry(db, name)?.ok_or_else(|| {
                    unsharded("Collection must be sharded so migrations can be blocked")
                })?;
                replacement::idle(&row)?;
                if allow {
                    row.remove("permitMigrations");
                } else {
                    row.insert("permitMigrations", false);
                }
                self.update_routing_row("collections", &row)?;
            }
            Change::Configure {
                ns,
                size,
                merge,
                balance,
                defrag,
            } => {
                let advance =
                    size.is_some() || merge.is_some() || balance.is_some() || defrag == Some(true);
                if !advance && defrag.is_none() {
                    return Ok(doc! {"ok":1.0});
                }
                let (db, name) = ns.split_once('.').ok_or_else(invalid)?;
                let Some(mut row) = self.routing_entry(db, name)? else {
                    if defrag == Some(false) {
                        return Err(Error::new(
                            26,
                            "NamespaceNotFound",
                            format!("collection {ns} not found"),
                        ));
                    }
                    return Err(unsharded(format!(
                        "Expected to match one doc for query {{ _id: \"{ns}\" }} but matched 0"
                    )));
                };
                if row.get_bool("unsplittable") == Ok(true) {
                    return Err(unsharded(format!("Expected collection {ns} to be sharded")));
                }
                if let Some(bytes) = size {
                    if bytes == 0 {
                        row.remove("maxChunkSizeBytes");
                    } else {
                        row.insert("maxChunkSizeBytes", bytes);
                    }
                }
                if let Some(enabled) = merge {
                    row.insert("enableAutoMerge", enabled);
                }
                if let Some(enabled) = balance {
                    row.insert("noBalance", !enabled);
                }
                match defrag {
                    Some(true) => {
                        row.insert("defragmentCollection", true);
                        row.remove("defragmentationPhase");
                    }
                    Some(false) if row.get_bool("defragmentCollection") == Ok(true) => {
                        row.insert("defragmentationPhase", "finished");
                    }
                    _ => (),
                }
                if advance {
                    let mut map = ChunkMap::load(self, ns, false)?;
                    let mut newest = map
                        .chunks
                        .iter()
                        .find(|c| c.get_timestamp("lastmod") == Ok(map.version))
                        .ok_or_else(invalid)?
                        .clone();
                    newest.insert("lastmod", map.bump()?);
                    self.update_routing_row("chunks", &newest)?;
                }
                self.update_routing_row("collections", &row)?;
            }
        }
        Ok(doc! {"ok":1.0})
    }

    fn placement_violation(&mut self, row: &Document, ns: &str) -> Result<Option<&'static str>> {
        // Only an actual chunk on the draining shard violates placement.
        // Being the database primary is a separate removal obligation.
        for shard in self.registered_shards()? {
            if shard.get_bool("draining") == Ok(true) {
                let owner = shard.get_str("_id").map_err(|_| invalid())?;
                if self
                    .routing_chunks(row)?
                    .iter()
                    .any(|c| c.get_str("shard") == Ok(owner))
                {
                    return Ok(Some("draining"));
                }
            }
        }
        let ranges = self.zones(ns)?;
        if ranges.is_empty() {
            return Ok(self.local_imbalance(row)?.then_some("chunksImbalance"));
        }
        let chunks = self.routing_chunks(row)?;
        let shard = self.config_shard()?.ok_or_else(invalid)?;
        for range in &ranges {
            let tag = range.get_str("tag").map_err(|_| invalid())?;
            if !shard
                .get_array("tags")
                .is_ok_and(|tags| tags.iter().any(|v| v.as_str() == Some(tag)))
            {
                return Ok(Some("zoneViolation"));
            }
        }
        let map = ChunkMap::from_sorted(row.clone(), chunks)?;
        Ok((!chunks::ZoneEdges::new(&map, &ranges)?.cuts.is_empty()).then_some("zoneViolation"))
    }
}
