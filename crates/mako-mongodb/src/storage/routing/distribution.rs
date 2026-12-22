//! Count uncompressed BSON under the physical collection identity. A
//! retired tree keeps its old identity even if the namespace is reused.
//! No socket operation may take place inside a storage transaction.
use super::*;

#[derive(PartialEq)]
struct PlacementRow {
    ns: String,
    uuid: [u8; 16],
    local: bool,
    peer: Option<(String, String)>,
    // Keep the full bounds and versions so a move between the same two
    // owners also invalidates an in-flight measurement.
    chunks: Vec<Document>,
}

#[derive(Default)]
struct Size {
    count: i64,
    bytes: i64,
}

impl Size {
    fn measure(&mut self, tx: &mut DocumentTransaction<'_>, id: &[u8; 12]) -> Result<()> {
        super::super::data_size::tree_sizes(&mut tx.inner, tx.table, id, |size| {
            crate::session_cache::check_interrupt()?;
            self.bytes = self
                .bytes
                .checked_add(size)
                .ok_or_else(|| Error::new(15, "Overflow", "shard byte count exceeds int64"))?;
            self.count += 1;
            Ok(true)
        })
    }

    fn report(self, name: &str, orphaned: Self) -> Bson {
        doc! {
            "shardName":name,
            "numOwnedDocuments":self.count,
            "ownedSizeBytes":self.bytes,
            "numOrphanedDocs":orphaned.count,
            "orphanedSizeBytes":orphaned.bytes,
        }
        .into()
    }
}

impl Store {
    pub(crate) fn sharded_distribution(&self, worker: &mut Worker) -> Result<Snapshot> {
        let _binary = crate::collation::Collation::default().enter();
        // A local-only deployment needs just one committed snapshot.
        let mut layout = Vec::new();
        if let Some(snapshot) = self.read_transaction(worker, |tx| {
            layout = tx.distribution_layout()?;
            if layout.iter().any(|r| r.peer.is_some()) {
                Ok(None)
            } else {
                tx.write_distribution(&layout, BTreeMap::new()).map(Some)
            }
        })? {
            return Ok(snapshot);
        }
        let mut remote = BTreeMap::new();
        for row in &layout {
            if let Some((_, host)) = &row.peer {
                crate::session_cache::check_interrupt()?;
                let node = self.replica.get().ok_or_else(invalid)?;
                let (db, coll) = row.ns.split_once('.').ok_or_else(invalid)?;
                let (count, bytes) =
                    crate::router::peer::read_distribution(node, host, db, coll, row.uuid)?;
                remote.insert(row.uuid, Size { count, bytes });
            }
        }
        self.read_transaction(worker, |tx| tx.distribution_snapshot(&layout, remote))
    }
}

impl DocumentTransaction<'_> {
    fn distribution_layout(&mut self) -> Result<Vec<PlacementRow>> {
        let mut registered = BTreeMap::new();
        for shard in self.registered_shards()? {
            if shard.get_i32("state") != Ok(1) {
                return Err(invalid());
            }
            let id = shard.get_str("_id").map_err(|_| invalid())?.to_owned();
            let host = shard.get_str("host").map_err(|_| invalid())?.to_owned();
            registered.insert(id, host);
        }
        let mut chunks = BTreeMap::<_, Vec<_>>::new();
        for chunk in self.routing_rows("chunks", |_| true)? {
            chunks.entry(round::uuid(&chunk)?).or_default().push(chunk);
        }
        let mut layout = Vec::new();
        for row in self.routing_rows("collections", |d| d.get_bool("unsplittable") != Ok(true))? {
            crate::session_cache::check_interrupt()?;
            let uuid = round::uuid(&row)?;
            let chunks = chunks.remove(&uuid).unwrap_or_default();
            let mut local = false;
            let mut peer = None;
            for chunk in &chunks {
                let id = chunk.get_str("shard").map_err(|_| invalid())?;
                let host = registered.get(id).ok_or_else(invalid)?;
                if id == "config" {
                    local = true;
                } else if peer.is_none() {
                    peer = Some((id.to_owned(), host.clone()));
                } else if peer.as_ref().is_some_and(|(other, _)| other != id) {
                    return Err(invalid());
                }
            }
            let ns = row.get_str("_id").map_err(|_| invalid())?.to_owned();
            layout.push(PlacementRow {
                ns,
                uuid,
                local,
                peer,
                chunks,
            });
        }
        Ok(layout)
    }

    fn distribution_snapshot(
        &mut self,
        expected: &[PlacementRow],
        remote: BTreeMap<[u8; 16], Size>,
    ) -> Result<Snapshot> {
        if self.distribution_layout()? != expected {
            return Err(Error::new(
                13388,
                "StaleConfig",
                "Placement changed while measuring the shards",
            ));
        }
        self.write_distribution(expected, remote)
    }

    fn write_distribution(
        &mut self,
        expected: &[PlacementRow],
        mut remote: BTreeMap<[u8; 16], Size>,
    ) -> Result<Snapshot> {
        let mut retired = BTreeMap::<_, Vec<_>>::new();
        self.visit_retirements(|uuid, id| retired.entry(uuid).or_default().push(id))?;
        let mut writer = SnapshotWriter::new()?;
        for row in expected {
            let mut shards = Vec::new();
            let mut orphaned = Size::default();
            if let Some(ids) = retired.remove(&row.uuid) {
                for id in ids {
                    orphaned.measure(self, &id)?;
                }
            }
            if row.local || orphaned.count > 0 {
                let mut owned = Size::default();
                if row.local {
                    let (db, coll) = row.ns.split_once('.').ok_or_else(invalid)?;
                    let meta = self.lookup_collection(db, coll)?.ok_or_else(invalid)?;
                    if meta.uuid.bytes() != row.uuid {
                        return Err(invalid());
                    }
                    owned.measure(self, &meta.id)?;
                }
                shards.push(owned.report("config", orphaned));
            }
            if let Some((name, _)) = &row.peer {
                let owned = remote.remove(&row.uuid).ok_or_else(invalid)?;
                shards.push(owned.report(name, Size::default()));
            }
            if !shards.is_empty() {
                writer.push(&doc! {"ns": &row.ns, "shards":shards})?;
            }
        }
        writer.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::router::collection::ShardCollection;

    const LOCAL: &str = "cfg/localhost:1";
    const PEER: &str = "data/localhost:2";

    fn setup(tx: &mut DocumentTransaction<'_>) -> Result<i64> {
        tx.init_router(LOCAL)?;
        tx.activate_shard(LOCAL)?;
        tx.register_data_shard(PEER, "east")?;
        tx.assign_database("shop", Some("config"))?;
        tx.set_balancing(false)?;
        let mut size = 0;
        for label in ["a", "snow 雪"] {
            let row = doc! {"_id":size,"value":label};
            size += crate::codec::encode(&row)?.len() as i64;
            tx.insert("shop", "items", &row)?;
        }
        tx.insert("shop", "unsharded", &doc! {"_id": 1})?;
        let cmd = doc! {"shardCollection":"shop.items","key":{"_id":1}};
        tx.shard_collection(&ShardCollection::parse(&cmd, "shardCollection")?)?;
        let index = crate::index_spec::normalize(&doc! {"name":"values","key":{"value":1}})?;
        tx.build_placement_index("shop", "items", &index)?;
        tx.drain_config_shard(LOCAL, PEER)?;
        tx.set_balancing(true)?;
        Ok(size)
    }

    fn entries(mut snapshot: Snapshot) -> Result<Vec<Bson>> {
        let (rows, _) = snapshot.page(2)?;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].get_str("ns"), Ok("shop.items"));
        Ok(rows[0].get_array("shards").unwrap().clone())
    }

    #[test]
    fn only_remaining_retired_records_count_as_orphans() -> Result<()> {
        let store = Store::in_memory_config()?;
        let mut worker = store.attach_worker()?;
        let bytes = store.transaction(&mut worker, setup)?;
        let initial = entries(store.sharded_distribution(&mut worker)?)?;
        assert_eq!(
            initial,
            [Size { count: 2, bytes }.report("config", Size::default())]
        );
        let old = store.read_transaction(&mut worker, |tx| tx.distribution_layout())?;
        let plan =
            store.read_transaction(&mut worker, |tx| Ok(tx.evacuation(LOCAL, PEER)?.unwrap()))?;
        store.transaction(&mut worker, |tx| {
            tx.publish_evacuation(LOCAL, PEER, &plan, 0)
        })?;
        let layout = store.read_transaction(&mut worker, |tx| {
            let result = tx.distribution_snapshot(&old, BTreeMap::new());
            assert_eq!(result.err().unwrap().code, 13388);
            let layout = tx.distribution_layout()?;
            assert!(tx.distribution_snapshot(&layout, BTreeMap::new()).is_err());
            Ok(layout)
        })?;
        assert_eq!(layout.len(), 1);
        assert_eq!(layout[0].peer, Some(("east".into(), PEER.into())));
        let read = |tx: &mut DocumentTransaction<'_>| {
            let remote = BTreeMap::from([(
                layout[0].uuid,
                Size {
                    count: 3,
                    bytes: bytes + 29,
                },
            )]);
            entries(tx.distribution_snapshot(&layout, remote)?)
        };
        let donor = Size::default().report("config", Size { count: 2, bytes });
        let owner = Size {
            count: 3,
            bytes: bytes + 29,
        }
        .report("east", Size::default());
        let both = [donor, owner.clone()];
        assert_eq!(store.read_transaction(&mut worker, read)?, both);
        store.transaction(&mut worker, |tx| {
            assert!(tx.reclaim_range(i64::MAX)?);
            Ok(())
        })?;
        assert_eq!(store.read_transaction(&mut worker, read)?, both);
        for _ in 0..100 {
            if !store.reclaim_batch(&mut worker)? {
                break;
            }
        }
        assert_eq!(store.read_transaction(&mut worker, read)?, [owner]);
        Ok(())
    }
}
