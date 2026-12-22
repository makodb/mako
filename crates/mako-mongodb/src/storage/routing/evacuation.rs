//! Evacuation of a whole, one-chunk collection from a draining config
//! shard. Publication is conditional on the exact image that was copied.
use super::*;
use crate::{codec, router::chunk::ChunkMap};

pub(crate) struct Plan {
    map: ChunkMap,
    owner: String,
    image: Image,
}

#[derive(PartialEq)]
pub(crate) struct Image {
    ns: String,
    uuid: Uuid,
    rows: Vec<Vec<u8>>,
}

fn changed() -> Error {
    Error::new(
        117,
        "ConflictingOperationInProgress",
        "Range changed during evacuation",
    )
}

impl Plan {
    pub(crate) fn image(&self) -> Result<Document> {
        let documents = self
            .image
            .rows
            .iter()
            .map(|b| codec::decode(b))
            .collect::<Result<Vec<_>>>()?;
        Ok(doc! {"ns":&self.image.ns, "uuid":self.image.uuid, "documents":documents})
    }
}

impl Image {
    pub(crate) fn parse(body: &Document) -> Result<Self> {
        let ns = body.get_str("ns").map_err(|_| invalid())?;
        let (db, name) = ns.split_once('.').ok_or_else(invalid)?;
        let docs = body.get_array("documents").map_err(|_| invalid())?;
        if body.len() != 3
            || matches!(db, "" | "admin" | "local" | "config")
            || name.is_empty()
            || name.starts_with("system.")
            || docs.len() > movement::COPY_ROWS
        {
            return Err(invalid());
        }
        crate::request_metadata::database_name(db.as_bytes())?;
        let mut bytes = 0;
        let mut rows = Vec::new();
        for doc in docs {
            let doc = doc
                .as_document()
                .filter(|d| d.contains_key("_id"))
                .ok_or_else(invalid)?;
            let raw = codec::encode(doc)?;
            bytes += raw.len();
            if bytes > movement::COPY_BYTES {
                return Err(invalid());
            }
            rows.push(raw);
        }
        Ok(Self {
            ns: ns.into(),
            uuid: Uuid::from_bytes(round::uuid(body)?),
            rows,
        })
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
            let uuid = match self.eligible_source(&source) {
                Err(e) if e.code == 115 => continue,
                result => result?,
            };
            if uuid.bytes() != round::uuid(&map.row)? {
                return Err(invalid());
            }
            let rows = match self.bounded_rows(db, coll) {
                Err(e) if e.code == 115 => continue,
                result => result?,
            };
            return Ok(Some(Plan {
                map,
                owner: owner.into(),
                image: Image { ns, uuid, rows },
            }));
        }
        Ok(None)
    }

    /// Do not adopt an unrelated collection or overwrite a partial copy.
    /// An identical durable copy can be acknowledged again after a lost reply.
    pub(crate) fn receive_evacuation(&mut self, image: &Image) -> Result<()> {
        let (db, coll) = image.ns.split_once('.').ok_or_else(invalid)?;
        self.writable_namespace(db, coll)?;
        if let Some(meta) = self.lookup_collection(db, coll)? {
            if meta.uuid != image.uuid
                || !meta.indexes.is_empty()
                || !meta.options.is_empty()
                || meta.identifier_version != 2
            {
                return Err(changed());
            }
        } else {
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
            for raw in &image.rows {
                self.insert(db, coll, &codec::decode(raw)?)?;
            }
        }
        if self.bounded_rows(db, coll)? != image.rows {
            return Err(changed());
        }
        Ok(())
    }

    pub(crate) fn publish_evacuation(
        &mut self,
        local: &str,
        peer: &str,
        plan: &Plan,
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
        self.retire_physical(db, coll, &meta)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::router::collection::ShardCollection;

    const LOCAL: &str = "cfg/localhost:1";
    const PEER: &str = "data/localhost:2";

    fn setup(tx: &mut DocumentTransaction<'_>) -> Result<()> {
        tx.init_router(LOCAL)?;
        tx.activate_shard(LOCAL)?;
        tx.register_data_shard(PEER, "east")?;
        tx.assign_database("shop", Some("config"))?;
        tx.set_balancing(false)?;
        for id in [4, -3, 5] {
            tx.insert("shop", "items", &doc! {"_id":id,"value":10_i64})?;
        }
        let cmd = doc! {"shardCollection":"shop.items","key":{"_id":1}};
        tx.shard_collection(&ShardCollection::parse(&cmd, "shardCollection")?)?;
        assert!(tx.evacuation(LOCAL, PEER)?.is_none());
        Ok(())
    }

    fn initialize(tx: &mut DocumentTransaction<'_>) -> Result<()> {
        setup(tx)?;
        tx.drain_config_shard(LOCAL, PEER)?;
        assert!(tx.evacuation(LOCAL, PEER)?.is_none());
        tx.set_balancing(true)?;
        Ok(())
    }

    #[test]
    fn acknowledged_copy_survives_retry_before_ownership_changes() -> Result<()> {
        let store = Store::in_memory_config()?;
        let mut worker = store.attach_worker()?;
        store.transaction(&mut worker, initialize)?;
        let plan =
            store.read_transaction(&mut worker, |tx| Ok(tx.evacuation(LOCAL, PEER)?.unwrap()))?;
        let image = Image::parse(&plan.image()?)?;
        assert!(plan.image == image);
        let raw = plan.image()?;
        let recipient = std::thread::spawn(move || {
            let copy = Image::parse(&raw)?;
            let peer = Store::in_memory()?;
            let mut worker = peer.attach_worker()?;
            peer.transaction(&mut worker, |tx| tx.receive_evacuation(&copy))?;
            peer.transaction(&mut worker, |tx| tx.receive_evacuation(&copy))?;
            peer.read_transaction(&mut worker, |tx| {
                assert_eq!(tx.catalog_entry("shop", "items")?.unwrap().uuid, copy.uuid);
                assert_eq!(tx.bounded_rows("shop", "items")?, copy.rows);
                Ok::<_, Error>(())
            })
        });
        recipient.join().unwrap()?;
        store.transaction(&mut worker, |tx| {
            assert!(tx.remote_target("shop", Some("items"))?.is_none());
            tx.publish_evacuation(LOCAL, PEER, &plan)
        })?;
        store.transaction(&mut worker, |tx| {
            assert!(tx.evacuation(LOCAL, PEER)?.is_none());
            assert!(tx.lookup_collection("shop", "items")?.is_none());
            assert_eq!(
                tx.remote_target("shop", Some("items"))?,
                Some((PEER.to_owned(), true))
            );
            assert!(tx.remote_target("shop", Some("other"))?.is_none());
            assert!(tx.distributed("shop", "items")?.is_none());
            let row = tx.sharded_entry("shop", "items")?.unwrap();
            assert_eq!(round::uuid(&row)?, image.uuid.bytes());
            let chunks = tx.routing_chunks(&row)?;
            assert_eq!(chunks.len(), 1);
            assert_eq!(chunks[0].get_str("shard"), Ok("east"));
            let history = chunks[0].get_array("history").unwrap();
            assert_eq!(history[0]["shard"].as_str(), Some("east"));
            assert_eq!(history[1]["shard"].as_str(), Some("config"));
            let mut remote = PeerCollections::new();
            remote.insert("items".into(), image.uuid.bytes());
            tx.move_primary("shop", "east", PEER, &remote)?;
            assert_eq!(
                tx.drain_config_shard(LOCAL, PEER)?.get_str("state"),
                Ok("completed")
            );
            assert_eq!(
                tx.remote_target("shop", Some("items"))?,
                Some((PEER.to_owned(), true))
            );
            Ok(())
        })
    }

    #[test]
    fn backup_lock_defers_publication_until_another_round() -> Result<()> {
        let store = Store::in_memory_config()?;
        let mut worker = store.attach_worker()?;
        store.transaction(&mut worker, initialize)?;
        let plan =
            store.read_transaction(&mut worker, |tx| Ok(tx.evacuation(LOCAL, PEER)?.unwrap()))?;
        store.backup_command(
            "fsync",
            "",
            &doc! {"fsync":1,"lock":true,"$db":"admin"},
            None,
            false,
        )?;
        let attempt =
            store.evacuation_write(&mut worker, |tx| tx.publish_evacuation(LOCAL, PEER, &plan));
        assert_eq!(attempt.unwrap_err().code, 117);
        store.backup_command(
            "fsyncUnlock",
            "",
            &doc! {"fsyncUnlock":1,"$db":"admin"},
            None,
            false,
        )?;
        store.evacuation_write(&mut worker, |tx| tx.publish_evacuation(LOCAL, PEER, &plan))
    }

    #[test]
    fn an_oversized_namespace_does_not_block_a_smaller_one() -> Result<()> {
        let store = Store::in_memory_config()?;
        let mut worker = store.attach_worker()?;
        store.transaction(&mut worker, |tx| {
            setup(tx)?;
            for id in 10..10 + movement::COPY_ROWS as i32 {
                tx.insert("shop", "items", &doc! {"_id":id})?;
            }
            tx.insert("shop", "other", &doc! {"_id":1})?;
            let cmd = doc! {"shardCollection":"shop.other","key":{"_id":1}};
            tx.shard_collection(&ShardCollection::parse(&cmd, "shardCollection")?)?;
            tx.drain_config_shard(LOCAL, PEER)?;
            tx.set_balancing(true)?;
            assert_eq!(tx.evacuation(LOCAL, PEER)?.unwrap().image.ns, "shop.other");
            Ok(())
        })
    }

    #[test]
    fn changed_donor_cannot_publish_a_stale_image() -> Result<()> {
        let store = Store::in_memory_config()?;
        let mut worker = store.attach_worker()?;
        store.transaction(&mut worker, initialize)?;
        let plan =
            store.read_transaction(&mut worker, |tx| Ok(tx.evacuation(LOCAL, PEER)?.unwrap()))?;
        store.transaction(&mut worker, |tx| {
            tx.insert("shop", "items", &doc! {"_id":0})?;
            Ok(())
        })?;
        let result = store.transaction(&mut worker, |tx| tx.publish_evacuation(LOCAL, PEER, &plan));
        assert_eq!(result.unwrap_err().code, 117);
        store.read_transaction(&mut worker, |tx| {
            assert!(tx.remote_target("shop", Some("items"))?.is_none());
            assert_eq!(tx.bounded_rows("shop", "items")?.len(), 4);
            Ok(())
        })
    }

    #[test]
    fn receiver_rejects_a_name_collision_and_an_altered_retry() -> Result<()> {
        let store = Store::in_memory()?;
        let mut worker = store.attach_worker()?;
        let mut image = Image {
            ns: "shop.items".into(),
            uuid: Uuid::new(),
            rows: vec![codec::encode(&doc! {"_id":1})?],
        };
        store.transaction(&mut worker, |tx| tx.receive_evacuation(&image))?;
        image.rows.clear();
        assert_eq!(
            store
                .transaction(&mut worker, |tx| tx.receive_evacuation(&image))
                .unwrap_err()
                .code,
            117
        );
        image.ns = "shop.other".into();
        assert_eq!(
            store
                .transaction(&mut worker, |tx| tx.receive_evacuation(&image))
                .unwrap_err()
                .code,
            117
        );
        image.ns = "shop.items".into();
        image.uuid = Uuid::new();
        assert_eq!(
            store
                .transaction(&mut worker, |tx| tx.receive_evacuation(&image))
                .unwrap_err()
                .code,
            117
        );
        store.read_transaction(&mut worker, |tx| {
            assert!(tx.catalog_entry("shop", "other")?.is_none());
            assert!(tx.get("shop", "items", &1.into())?.is_some());
            Ok(())
        })
    }
}
