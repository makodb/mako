//! Durable membership changes for the independent unsharded primary.
//! A move requires a quiescent database. All catalog effects commit together.
use super::*;

fn blocked(message: &'static str) -> Error {
    Error::new(20, "IllegalOperation", message)
}

impl DocumentTransaction<'_> {
    pub(crate) fn move_primary(
        &mut self,
        db: &str,
        destination: &str,
        peer: &str,
        remote: &PeerCollections,
    ) -> Result<()> {
        let key = Bson::String(db.into());
        let mut row = self.get("config", "databases", &key)?.ok_or_else(|| {
            Error::new(26, "NamespaceNotFound", format!("Database {db} not found"))
        })?;
        let current = row.get_str("primary").map_err(|_| invalid())?;
        let mut target = false;
        let mut source = false;
        let mut paired = false;
        for shard in self.registered_shards()? {
            let id = shard.get_str("_id").map_err(|_| invalid())?;
            if id != "config" {
                if shard.get_str("host") != Ok(peer) {
                    return Err(invalid());
                }
                paired = true;
            }
            source |= current == id;
            target |= destination == id && shard.get_bool("draining") != Ok(true);
        }
        if !source || !paired {
            return Err(blocked("A primary move requires two registered owners"));
        }
        if !target {
            return Err(no_shard(db, true));
        }
        if current == destination {
            return Ok(());
        }
        self.visit_collections(db, |_, _, _| {
            Err(blocked("Move collections before changing the primary"))
        })?;
        let prefix = format!("{db}.");
        // moveCollection can precede movePrimary. Only accept a non-empty
        // recipient if every collection is a published move with the same
        // owner, address, name and UUID. An unexpected peer row is a conflict.
        let tracked = self.routing_rows("collections", |row| {
            row.get_str("_id").is_ok_and(|ns| ns.starts_with(&prefix))
        })?;
        if tracked.len() != remote.len() {
            return Err(blocked("Move collections before changing the primary"));
        }
        for collection in tracked {
            let coll = collection
                .get_str("_id")
                .ok()
                .and_then(|ns| ns.strip_prefix(&prefix))
                .ok_or_else(invalid)?;
            let owner = self.foreign_collection(&collection)?;
            if !owner.is_some_and(|(name, address)| name == destination && address == peer)
                || remote.get(coll) != Some(&round::uuid(&collection)?)
            {
                return Err(blocked("Database placement does not match the recipient"));
            }
        }
        let at = self.clock.timestamp()?;
        let version = row.get_document_mut("version").map_err(|_| invalid())?;
        let next = version
            .get_i32("lastMod")
            .map_err(|_| invalid())?
            .checked_add(1)
            .ok_or_else(invalid)?;
        version.insert("lastMod", next);
        version.insert("timestamp", at);
        row.insert("primary", destination);
        self.record_owner(db, None, at, Some(destination))?;
        self.internal_write(|tx| {
            tx.delete("config", "databases", &key)?;
            tx.insert("config", "databases", &row)?;
            Ok(())
        })
    }

    /// The caller has checked the remote store outside this transaction.
    /// No nonempty data, chunk migration or zone reassignment is implied.
    pub(crate) fn drain_empty_shard(&mut self, name: &str, peer: &str) -> Result<Document> {
        let key = Bson::String(name.into());
        let row = self
            .get("config", "shards", &key)?
            .filter(|s| name != "config" && s.get_str("host") == Ok(peer))
            .ok_or_else(|| Error::new(70, "ShardNotFound", format!("Shard {name} not found")))?;
        if self
            .config_shard()?
            .is_none_or(|s| s.get_bool("draining") == Ok(true))
        {
            return Err(blocked("Cannot remove the last available shard"));
        }
        self.drain_registered_shard(name, row, Vec::new())
    }

    /// The router holds the placement gate across a separate, reciprocal
    /// peer check. Revalidate both registrations in the catalog transaction.
    pub(crate) fn config_donor(&mut self, local: &str, peer: Option<&str>) -> Result<Document> {
        let config = self
            .config_shard()?
            .ok_or_else(|| Error::new(70, "ShardNotFound", "Shard config does not exist"))?;
        if config.get_str("host") != Ok(local) || config.get_i32("state") != Ok(1) {
            return Err(invalid());
        }
        let available = self.registered_shards()?.into_iter().any(|row| {
            row.get_str("_id").is_ok_and(|id| id != "config")
                && peer.is_some_and(|host| row.get_str("host") == Ok(host))
                && row.get_i32("state") == Ok(1)
                && row.get_bool("draining") != Ok(true)
        });
        if !available {
            return Err(blocked(
                "Operation not allowed because it would remove the last shard",
            ));
        }
        Ok(config)
    }

    pub(crate) fn drain_config_shard(&mut self, local: &str, peer: &str) -> Result<Document> {
        let row = self.config_donor(local, Some(peer))?;
        // Local collections can predate routing metadata. A transactional
        // range scan includes staged entries and validates the range at commit.
        let mut collections = Vec::new();
        let mut start = vec![0];
        while let Some((key, _)) = self.inner.scan(self.table, &start, Some(&[1]), 1)?.pop() {
            let db = Self::catalog_database_name(&key)?;
            if !matches!(db, "config" | "local" | "admin") {
                let assigned = self
                    .get("config", "databases", &Bson::String(db.into()))?
                    .is_some_and(|database| database.get_str("primary") == Ok("config"));
                self.visit_collections(db, |tx, coll, _| {
                    if !assigned
                        || coll.starts_with("system.")
                        || tx.routing_entry(db, coll)?.is_some()
                    {
                        return Err(blocked(
                            "Resolve local placement before dedicating the config server",
                        ));
                    }
                    collections.push(format!("{db}.{coll}"));
                    Ok(())
                })?;
            }
            start = prefix_successor(&catalog_prefix(db)?);
        }
        self.drain_registered_shard("config", row, collections)
    }

    fn drain_registered_shard(
        &mut self,
        name: &str,
        mut row: Document,
        collections: Vec<String>,
    ) -> Result<Document> {
        let key = Bson::String(name.into());
        if row.get_array("tags").is_ok_and(|tags| !tags.is_empty())
            || !self
                .routing_rows("chunks", |r| r.get_str("shard") == Ok(name))?
                .is_empty()
        {
            return Err(blocked(
                "Drain placement and zone responsibilities before removing the shard",
            ));
        }
        let dbs = self
            .routing_rows("databases", |r| r.get_str("primary") == Ok(name))?
            .into_iter()
            .map(|r| r.get_str("_id").map(str::to_owned).map_err(|_| invalid()))
            .collect::<Result<Vec<_>>>()?;
        if row.get_bool("draining") != Ok(true) {
            row.insert("draining", true);
            self.internal_write(|tx| {
                tx.delete("config", "shards", &key)?;
                tx.insert("config", "shards", &row)?;
                Ok(())
            })?;
            return Ok(doc! {"state":"started", "shard":name, "dbsToMove":dbs,
            "collectionsToMove":collections, "ok":1.0});
        }
        if !dbs.is_empty() || !collections.is_empty() || !self.balancing()? {
            return Ok(
                doc! {"state":"ongoing", "remaining":{"dbs":dbs.len() as i64,
                "chunks":0_i64,"collectionsToMove":collections.len() as i64,"jumboChunks":0_i64},
                "dbsToMove":dbs, "collectionsToMove":collections, "ok":1.0},
            );
        }
        self.internal_write(|tx| tx.delete("config", "shards", &key))?;
        Ok(doc! {"state":"completed", "shard":name, "ok":1.0})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::routing::movement::Source;

    #[test]
    fn populated_drain_distinguishes_a_moved_collection_from_a_name_collision() -> Result<()> {
        let store = Store::in_memory_config()?;
        let mut worker = store.attach_worker()?;
        let local = "cfg/localhost:1";
        let db = "shop";
        let source = Source {
            db,
            coll: "stock",
            owner: "east",
            peer: "data/localhost:2",
        };
        store.transaction(&mut worker, |tx| {
            tx.init_router(local)?;
            tx.activate_shard(local)?;
            tx.register_data_shard(source.peer, source.owner)?;
            tx.assign_database(db, Some("config"))?;
            for name in ["stock", "scratch"] {
                tx.insert(db, name, &doc! {"_id":1})?;
            }
            Ok(())
        })?;
        let start =
            store.transaction(&mut worker, |tx| tx.drain_config_shard(local, source.peer))?;
        assert_eq!(start.get_str("state"), Ok("started"));
        assert_eq!(
            start["collectionsToMove"],
            Bson::Array(vec!["shop.scratch".into(), "shop.stock".into()])
        );
        store.transaction(&mut worker, |tx| {
            assert_eq!(
                tx.move_primary(db, source.owner, source.peer, &PeerCollections::new())
                    .unwrap_err()
                    .code,
                20
            );
            assert!(tx.drop_collection(db, "scratch")?);
            Ok(())
        })?;
        let blocked =
            store.transaction(&mut worker, |tx| tx.drain_config_shard(local, source.peer))?;
        assert_eq!(blocked["remaining"]["collectionsToMove"].as_i64(), Some(1));
        assert_eq!(
            blocked["collectionsToMove"],
            Bson::Array(vec!["shop.stock".into()])
        );
        let recipient = Uuid::new();
        store.transaction(&mut worker, |tx| {
            let uuid = tx.move_source(&source)?;
            let copied = tx.copy_source(&source, uuid)?;
            tx.publish_copy(&source, &copied, recipient)
        })?;
        let id = recipient.bytes();
        let actual = PeerCollections::from([("stock".into(), id)]);
        let mut extra = actual.clone();
        extra.insert("other".into(), Uuid::new().bytes());
        for wrong in [
            PeerCollections::new(),
            PeerCollections::from([("stock".into(), Uuid::new().bytes())]),
            PeerCollections::from([("renamed".into(), id)]),
            extra,
        ] {
            let err = store.transaction(&mut worker, |tx| {
                tx.move_primary(db, source.owner, source.peer, &wrong)
            });
            assert_eq!(err.unwrap_err().code, 20);
        }
        let primary =
            store.transaction(&mut worker, |tx| tx.drain_config_shard(local, source.peer))?;
        assert_eq!(primary.get_str("state"), Ok("ongoing"));
        assert_eq!(primary["remaining"]["collectionsToMove"].as_i64(), Some(0));
        assert_eq!(primary["remaining"]["dbs"].as_i64(), Some(1));
        store.transaction(&mut worker, |tx| {
            tx.move_primary(db, source.owner, source.peer, &actual)
        })?;
        let end = store.transaction(&mut worker, |tx| tx.drain_config_shard(local, source.peer))?;
        assert_eq!(end.get_str("state"), Ok("completed"));
        Ok(())
    }
}
