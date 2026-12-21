//! Distribution on the embedded router. The local config shard owns every
//! range. Verify that invariant in the same snapshot as the record counts.
use super::*;

impl DocumentTransaction<'_> {
    pub(crate) fn sharded_distribution(&mut self) -> Result<Snapshot> {
        let _binary = crate::collation::Collation::default().enter();
        let mut writer = SnapshotWriter::new()?;
        if self.config_shard()?.is_none() {
            return writer.finish();
        }
        let mut owned = BTreeSet::new();
        for chunk in self.routing_rows("chunks", |_| true)? {
            if chunk.get_str("shard") != Ok("config") {
                return Err(Error::unsupported("remote shard statistics unavailable"));
            }
            owned.insert(round::uuid(&chunk)?);
        }
        for row in self.routing_rows("collections", |d| d.get_bool("unsplittable") != Ok(true))? {
            crate::session_cache::check_interrupt()?;
            if !owned.contains(&round::uuid(&row)?) {
                // A primary without chunks or orphans contributes no entry.
                continue;
            }
            let ns = row.get_str("_id").map_err(|_| invalid())?;
            let (db, coll) = ns.split_once('.').ok_or_else(invalid)?;
            let meta = self.lookup_collection(db, coll)?.ok_or_else(invalid)?;
            if row.get("uuid") != Some(&Bson::from(meta.uuid)) {
                return Err(invalid());
            }
            let mut documents = 0_i64;
            let mut bytes = 0_i64;
            super::super::data_size::record_sizes(&mut self.inner, self.table, &meta, |size| {
                crate::session_cache::check_interrupt()?;
                bytes = bytes
                    .checked_add(size)
                    .ok_or_else(|| Error::new(15, "Overflow", "shard byte count exceeds int64"))?;
                documents += 1;
                Ok(true)
            })?;
            writer.push(&doc! { "ns": ns, "shards": [{
                "shardName":"config",
                "numOwnedDocuments":documents,
                "ownedSizeBytes":bytes,
                "numOrphanedDocs":0_i64,
                "orphanedSizeBytes":0_i64
            }]})?;
        }
        writer.finish()
    }
}
