//! Compute placement work on a committed read snapshot. Recheck the
//! collection identity, versions and ranges under the catalog gate before
//! changing any rows. A concurrent split, rename or policy edit wins.
use super::chunks::ZoneEdges;
use super::*;
use crate::{parameters::Limits, router::chunk::ChunkMap};

struct Plan {
    map: ChunkMap,
    zones: Vec<Document>,
    edits: Edits,
}
enum Edits {
    MarkJumbo(usize),
    Split(BTreeMap<usize, Vec<Document>>),
    Defragment(Vec<(usize, usize)>),
    Automatic(Vec<(usize, usize)>),
}

impl Store {
    pub(crate) fn balance_round(
        &self,
        worker: &mut Worker,
        address: &str,
        limits: &Limits,
    ) -> Result<bool> {
        let _binary = crate::collation::Collation::default().enter();
        let plans = self.read_transaction(worker, |tx| {
            if !tx.balancing()? {
                return Ok(None);
            }
            tx.verify_router(address)?;
            tx.round_plans(limits).map(Some)
        })?;
        let Some(plans) = plans else { return Ok(false) };
        for plan in plans {
            let mut gate = self.lock_catalog()?;
            // Do not wait for an unlock while holding the balancer mutex.
            if !self.diagnostic_write_allowed()? {
                break;
            }
            self.transaction_under_gate(worker, &mut gate, |tx| tx.apply_placement(plan))?;
        }
        Ok(true)
    }
}

pub(super) fn uuid(row: &Document) -> Result<[u8; 16]> {
    crate::session::uuid("uuid", row.get("uuid").ok_or_else(invalid)?)
}

impl DocumentTransaction<'_> {
    fn automatic_merging(&mut self) -> Result<bool> {
        Ok(self
            .get("config", "settings", &Bson::String("automerge".into()))?
            .is_none_or(|row| row.get_bool("enabled") != Ok(false)))
    }

    fn round_plans(&mut self, limits: &Limits) -> Result<Vec<Plan>> {
        let auto = self.automatic_merging()?;
        let rows = self.routing_rows("collections", |row| {
            row.get_bool("noBalance") != Ok(true)
                && row.get_bool("permitMigrations") != Ok(false)
                && row.get_bool("unsplittable") != Ok(true)
                && !row.contains_key("reshardingFields")
        })?;
        if rows.is_empty() {
            return Ok(Vec::new());
        }
        let may_migrate = self.can_balance_to_peer()?;
        // Group both catalogs once per round. Idle collections require no
        // extra scans, write transactions or replicated metadata changes.
        let mut chunks = BTreeMap::new();
        for chunk in self.routing_rows("chunks", |_| true)? {
            chunks
                .entry(uuid(&chunk)?)
                .or_insert_with(Vec::new)
                .push(chunk);
        }
        let mut ranges = BTreeMap::new();
        for zone in self.routing_rows("tags", |_| true)? {
            let ns = zone.get_str("ns").map_err(|_| invalid())?.to_owned();
            ranges.entry(ns).or_insert_with(Vec::new).push(zone);
        }
        let mut plans = Vec::new();
        for row in rows {
            crate::session_cache::check_interrupt()?;
            let ns = row.get_str("_id").map_err(|_| invalid())?;
            let parts = chunks.remove(&uuid(&row)?).ok_or_else(invalid)?;
            let zones = sorted_ranges(ranges.remove(ns).unwrap_or_default())?;
            let defrag = row.get_bool("defragmentCollection") == Ok(true);
            let eligible = auto && parts.len() > 1 && row.get_bool("enableAutoMerge") != Ok(false);
            let check_size = may_migrate
                && zones.is_empty()
                && !defrag
                && parts.iter().all(|p| p.get_str("shard") == Ok("config"))
                && parts.iter().any(|p| p.get_bool("jumbo") != Ok(true));
            if !defrag && !eligible && zones.is_empty() && !check_size {
                continue;
            }
            let map = ChunkMap::from_sorted(row, sorted_ranges(parts)?)?;
            if check_size {
                if let Some(i) = self.indivisible_imbalance(&map)? {
                    plans.push(Plan {
                        map,
                        zones,
                        edits: Edits::MarkJumbo(i),
                    });
                    continue;
                }
            }
            let edges = ZoneEdges::new(&map, &zones)?;
            let edits = if defrag {
                let merges = if map.row.get_str("defragmentationPhase") == Ok("finished")
                    || map.chunks.len() < 2
                {
                    Vec::new()
                } else {
                    compact_ranges(&map, &zones)?
                };
                Edits::Defragment(merges)
            } else if !edges.cuts.is_empty() {
                Edits::Split(edges.cuts)
            } else if eligible {
                let merges = self.auto_merges(&map, &edges, limits, 1000, Some(100))?;
                if merges.is_empty() {
                    continue;
                }
                Edits::Automatic(merges)
            } else {
                continue;
            };
            plans.push(Plan { map, zones, edits });
        }
        Ok(plans)
    }

    fn apply_placement(&mut self, plan: Plan) -> Result<()> {
        let Plan {
            mut map,
            zones,
            edits,
        } = plan;
        let ns = map.ns()?;
        let (db, name) = ns.split_once('.').ok_or_else(invalid)?;
        if !self.balancing()?
            || self.routing_entry(db, name)?.as_ref() != Some(&map.row)
            || self.zones(ns)? != zones
            || self.routing_chunks(&map.row)? != map.chunks
        {
            return Ok(());
        }
        match edits {
            Edits::MarkJumbo(index) => {
                // Data can change without advancing a chunk version.
                if self.can_balance_to_peer()? && self.indivisible_imbalance(&map)? == Some(index) {
                    self.set_jumbo(&mut map, index, true)?;
                }
            }
            Edits::Split(cuts) => {
                for (i, points) in cuts {
                    self.split_at(&mut map, i, &points)?;
                }
            }
            Edits::Automatic(merges) => {
                if self.automatic_merging()? {
                    for (first, last) in merges {
                        self.merge_chunks(&mut map, first, last, true)?;
                    }
                }
            }
            Edits::Defragment(merges) => {
                for (first, last) in merges {
                    self.merge_chunks(&mut map, first, last, false)?;
                }
                map.row.remove("defragmentCollection");
                map.row.remove("defragmentationPhase");
                self.update_routing_row("collections", &map.row)?;
            }
        }
        Ok(())
    }
}

// The first defragmentation step coalesces neighboring ranges with the
// same owner and zone. Size drives subsequent movement to other shards,
// so on a single shard this step needs no scan of the collection. A zone
// must contain a whole chunk to label it. The next round splits any newly
// uncovered zone boundaries.
fn compact_ranges(map: &ChunkMap, zones: &[Document]) -> Result<Vec<(usize, usize)>> {
    use crate::compare::compare_documents as compare;
    let mut groups = Vec::new();
    let mut first = 0;
    let mut current = None;
    let mut ranges = zones.iter().peekable();
    for (i, chunk) in map.chunks.iter().enumerate() {
        let min = map.point(i, "min")?;
        let max = map.point(i, "max")?;
        let mut label = None;
        while let Some(zone) = ranges.peek() {
            let lo = zone.get_document("min").map_err(|_| invalid())?;
            let hi = zone.get_document("max").map_err(|_| invalid())?;
            if !compare(hi, min)?.is_gt() {
                ranges.next();
                continue;
            }
            if !compare(lo, min)?.is_gt() && !compare(hi, max)?.is_lt() {
                label = Some(zone.get_str("tag").map_err(|_| invalid())?);
            }
            break;
        }
        if chunk.get_bool("jumbo") == Ok(true) || chunk.get_str("shard") != Ok("config") {
            if i > first + 1 {
                groups.push((first, i - 1));
            }
            first = i + 1;
        } else if current != label {
            if i > first + 1 {
                groups.push((first, i - 1));
            }
            first = i;
        }
        current = label;
    }
    if map.chunks.len() > first + 1 {
        groups.push((first, map.chunks.len() - 1));
    }
    Ok(groups)
}

#[cfg(test)]
mod tests {
    #[test]
    fn both_collection_switches_gate_new_balancer_rounds() -> super::Result<()> {
        use super::{doc, Limits, Store};
        use crate::router::{balancing::Change, collection::ShardCollection};

        let store = Store::in_memory_config()?;
        let mut worker = store.attach_worker()?;
        let ns = "round_gate.items";
        let addr = "example/localhost:27017";
        let limits = Limits::default();
        let configure = "configureCollectionBalancing";
        let allow = "setAllowMigrations";
        store.transaction(&mut worker, |tx| {
            tx.init_router(addr)?;
            tx.activate_shard(addr)?;
            let shard = doc! {"shardCollection":ns,"key":{"code":1}};
            tx.shard_collection(&ShardCollection::parse(&shard, "shardCollection")?)?;
            let start = doc! {"configureCollectionBalancing":ns,"defragmentCollection":true};
            tx.collection_balancing(&Change::parse(configure, &start)?)?;
            Ok(())
        })?;
        // Prepare a real defragmentation, then close one gate before applying
        // the plan. A stale round must leave the pending request intact.
        let plan = store.read_transaction(&mut worker, |tx| {
            Ok(tx.round_plans(&limits)?.pop().expect("pending work"))
        })?;
        store.transaction(&mut worker, |tx| {
            tx.collection_balancing(&Change::Migrations { ns, allow: false })?;
            tx.apply_placement(plan)
        })?;
        let count = |worker: &mut _| {
            store.read_transaction(worker, |tx| Ok(tx.round_plans(&limits)?.len()))
        };
        assert_eq!(count(&mut worker)?, 0);
        for (cmd, expected) in [
            (
                doc! {"configureCollectionBalancing":ns, "enableBalancing":false},
                0,
            ),
            (doc! {"setAllowMigrations":ns, "allowMigrations":true}, 0),
            (
                doc! {"configureCollectionBalancing":ns, "enableBalancing":true},
                1,
            ),
            (doc! {"setAllowMigrations":ns, "allowMigrations":false}, 0),
            (doc! {"setAllowMigrations":ns, "allowMigrations":true}, 1),
        ] {
            let name = if cmd.contains_key(allow) {
                allow
            } else {
                configure
            };
            store.transaction(&mut worker, |tx| {
                tx.collection_balancing(&Change::parse(name, &cmd)?)
            })?;
            assert_eq!(count(&mut worker)?, expected);
        }
        Ok(())
    }

    use super::*;
    use crate::router::{collection::ShardCollection, zone::Change};

    #[test]
    fn pending_jumbo_plan_rechecks_size_key_and_available_destination() -> Result<()> {
        let store = Store::in_memory_config()?;
        let mut worker = store.attach_worker()?;
        let ns = "shop.stock";
        let limits = Limits::default();
        let addr = "cfg/localhost:1";
        let plans = |worker: &mut _| store.read_transaction(worker, |tx| tx.round_plans(&limits));
        let candidate = |worker: &mut _| -> Result<Plan> {
            let mut entries = plans(worker)?;
            assert_eq!(entries.len(), 1);
            let plan = entries.pop().unwrap();
            assert!(matches!(plan.edits, Edits::MarkJumbo(1)));
            Ok(plan)
        };
        let marked = |worker: &mut _| {
            store.read_transaction(worker, |tx| {
                let map = ChunkMap::load(tx, ns, false)?;
                assert_eq!(map.chunks.len(), 2);
                assert_ne!(map.chunks[0].get_bool("jumbo"), Ok(true));
                Ok((map.chunks[1].get_bool("jumbo") == Ok(true), map.version))
            })
        };
        let item = |id| doc! {"_id":id, "x":7, "payload":"b".repeat(1024*1024)};
        store.transaction(&mut worker, |tx| {
            tx.init_router(addr)?;
            tx.activate_shard(addr)?;
            tx.shard_collection(&ShardCollection::parse(
                &doc! {"shardCollection":ns,"key":{"x":1}},
                "shardCollection",
            )?)?;
            tx.collection_balancing(&crate::router::balancing::Change::parse(
                "configureCollectionBalancing",
                &doc! {"configureCollectionBalancing":ns,"chunkSize":1,"enableAutoMerger":false},
            )?)?;
            let mut map = ChunkMap::load(tx, ns, false)?;
            tx.split_chunk(&mut map, 0, doc! {"x":7})?;
            for id in 0..3 {
                tx.insert("shop", "stock", &item(id))?;
            }
            Ok(())
        })?;
        assert!(plans(&mut worker)?.is_empty());
        store.transaction(&mut worker, |tx| {
            tx.register_data_shard("data/localhost:2", "east")
        })?;
        let prior = marked(&mut worker)?;
        assert!(!prior.0);
        // A concurrent delete invalidates the byte threshold, even though
        // the UUID, boundaries and chunk version have not changed.
        let large = candidate(&mut worker)?;
        store.transaction(&mut worker, |tx| {
            tx.delete("shop", "stock", &Bson::Int32(0))
        })?;
        store.transaction(&mut worker, |tx| tx.apply_placement(large))?;
        assert_eq!(marked(&mut worker)?, prior);
        assert!(plans(&mut worker)?.is_empty());
        store.transaction(&mut worker, |tx| tx.insert("shop", "stock", &item(0)))?;
        let same_key = candidate(&mut worker)?;
        store.transaction(&mut worker, |tx| {
            tx.insert("shop", "stock", &doc! {"_id":4,"x":8})
        })?;
        store.transaction(&mut worker, |tx| tx.apply_placement(same_key))?;
        assert_eq!(marked(&mut worker)?, prior);
        assert!(plans(&mut worker)?.is_empty());
        store.transaction(&mut worker, |tx| {
            tx.delete("shop", "stock", &Bson::Int32(4))
        })?;
        let active = candidate(&mut worker)?;
        store.transaction(&mut worker, |tx| tx.set_balancing(false))?;
        store.transaction(&mut worker, |tx| tx.apply_placement(active))?;
        assert_eq!(marked(&mut worker)?, prior);
        store.transaction(&mut worker, |tx| tx.set_balancing(true))?;
        assert!(store.balance_round(&mut worker, addr, &limits)?);
        let changed = marked(&mut worker)?;
        assert!(changed.0);
        assert_eq!(changed.1.increment, prior.1.increment + 1);
        assert!(plans(&mut worker)?.is_empty());
        store.transaction(&mut worker, |tx| {
            let mut map = ChunkMap::load(tx, ns, false)?;
            tx.clear_jumbo(&mut map, 1)
        })?;
        let pending = candidate(&mut worker)?;
        let cleared = marked(&mut worker)?;
        assert_eq!(cleared.1.increment, changed.1.increment + 1);
        assert!(!cleared.0);
        store.transaction(&mut worker, |tx| {
            let mut shard = tx
                .get("config", "shards", &Bson::String("east".to_owned()))?
                .unwrap();
            shard.insert("draining", true);
            tx.update_routing_row("shards", &shard)
        })?;
        store.transaction(&mut worker, |tx| tx.apply_placement(pending))?;
        assert_eq!(marked(&mut worker)?, cleared);
        assert!(plans(&mut worker)?.is_empty());
        Ok(())
    }

    #[test]
    fn mixed_jumbo_rechecks_the_collection_average_and_the_selected_endpoints() -> Result<()> {
        let store = Store::in_memory_config()?;
        let mut worker = store.attach_worker()?;
        let ns = "shop.stock";
        let limits = Limits::default();
        let addr = "cfg/localhost:1";
        let plans = |worker: &mut _| store.read_transaction(worker, |tx| tx.round_plans(&limits));
        let marks = |worker: &mut _| {
            store.read_transaction(worker, |tx| {
                let map = ChunkMap::load(tx, ns, false)?;
                Ok(map
                    .chunks
                    .iter()
                    .map(|row| row.get_bool("jumbo") == Ok(true))
                    .collect::<Vec<_>>())
            })
        };
        store.transaction(&mut worker, |tx| {
            tx.init_router(addr)?;
            tx.activate_shard(addr)?;
            tx.shard_collection(&ShardCollection::parse(
                &doc! {"shardCollection":ns, "key":{"x":1}},
                "shardCollection",
            )?)?;
            tx.collection_balancing(&crate::router::balancing::Change::parse(
                "configureCollectionBalancing",
                &doc! {"configureCollectionBalancing":ns, "chunkSize":1,"enableAutoMerger":false},
            )?)?;
            let mut map = ChunkMap::load(tx, ns, false)?;
            tx.split_at(&mut map, 0, &[doc! {"x":7}, doc! {"x":9}])?;
            for id in 0..4 {
                tx.insert(
                    "shop",
                    "stock",
                    &doc! {"_id":id,"x":7,"payload":"a".repeat(1024*1024)},
                )?;
            }
            tx.insert("shop", "stock", &doc! {"_id":4,"x":6})?;
            tx.insert("shop", "stock", &doc! {"_id":5,"x":9})?;
            tx.register_data_shard("data/localhost:2", "east")
        })?;
        let plan = plans(&mut worker)?.pop().expect("one oversized range");
        assert!(matches!(plan.edits, Edits::MarkJumbo(1)));
        // Lower the collection average without changing a key or record
        // in the candidate. Four records can now migrate together.
        store.transaction(&mut worker, |tx| {
            for id in 6..9 {
                tx.insert("shop", "stock", &doc! {"_id":id,"x":9})?;
            }
            Ok(())
        })?;
        store.transaction(&mut worker, |tx| tx.apply_placement(plan))?;
        assert_eq!(marks(&mut worker)?, [false; 3]);
        assert!(plans(&mut worker)?.is_empty());
        store.transaction(&mut worker, |tx| {
            for id in 6..9 {
                tx.delete("shop", "stock", &Bson::Int32(id))?;
            }
            Ok(())
        })?;
        let next = plans(&mut worker)?.pop().expect("size limit restored");
        store.transaction(&mut worker, |tx| {
            tx.insert("shop", "stock", &doc! {"_id":6,"x":8})
        })?;
        store.transaction(&mut worker, |tx| tx.apply_placement(next))?;
        assert_eq!(marks(&mut worker)?, [false; 3]);
        assert!(plans(&mut worker)?.is_empty());
        store.transaction(&mut worker, |tx| {
            tx.delete("shop", "stock", &Bson::Int32(6))
        })?;
        assert!(store.balance_round(&mut worker, addr, &limits)?);
        assert_eq!(marks(&mut worker)?, [false, true, false]);
        assert!(plans(&mut worker)?.is_empty());
        Ok(())
    }

    #[test]
    fn stale_balance_plans_cannot_overwrite_new_chunks_or_removed_zones() -> Result<()> {
        let store = Store::in_memory_config()?;
        let mut worker = store.attach_worker()?;
        let ns = "shop.placements";
        let (min, max) = (doc! {"x":1}, doc! {"x":2});
        let policy = |add| Change::Range {
            ns,
            min: &min,
            max: &max,
            zone: if add { Some("west") } else { None },
        };
        let limits = Limits::default();
        store.transaction(&mut worker, |tx| {
            tx.init_router("cfg/localhost:1")?;
            tx.activate_shard("cfg/localhost:1")?;
            tx.shard_collection(&ShardCollection::parse(
                &doc! {"shardCollection":ns,"key":{"x":1}},
                "shardCollection",
            )?)?;
            tx.zone(&Change::Membership {
                shard: "config",
                zone: "west",
                add: true,
            })?;
            tx.zone(&policy(true))
        })?;
        for split in [true, false] {
            let mut plans = store.read_transaction(&mut worker, |tx| tx.round_plans(&limits))?;
            assert_eq!(plans.len(), 1);
            let plan = plans.pop().unwrap();
            store.transaction(&mut worker, |tx| {
                if split {
                    let mut map = ChunkMap::load(tx, ns, false)?;
                    tx.split_chunk(&mut map, 0, doc! {"x":0})?;
                } else {
                    tx.zone(&policy(false))?;
                }
                Ok(())
            })?;
            store.transaction(&mut worker, |tx| tx.apply_placement(plan))?;
            store.read_transaction(&mut worker, |tx| {
                let current = ChunkMap::load(tx, ns, false)?;
                assert_eq!(current.chunks.len(), 2);
                assert_eq!(current.point(0, "max")?, &doc! {"x":0});
                assert_eq!(current.version.increment, 2);
                Ok(())
            })?;
        }
        Ok(())
    }
}
