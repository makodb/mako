//! Durable membership changes for the independent unsharded primary.
//! A move requires a quiescent database. All catalog effects commit together.
use super::*;

fn blocked(message: &'static str) -> Error {
    Error::new(20, "IllegalOperation", message)
}

impl DocumentTransaction<'_> {
    pub(crate) fn move_empty_primary(
        &mut self,
        db: &str,
        destination: &str,
        peer: &str,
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
        if !self
            .routing_rows("collections", |row| {
                row.get_str("_id").is_ok_and(|ns| ns.starts_with(&prefix))
            })?
            .is_empty()
        {
            return Err(blocked("Database contains tracked collections"));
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
        self.drain_registered_shard(name, row)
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
        let mut start = vec![0];
        while let Some((key, _)) = self.inner.scan(self.table, &start, Some(&[1]), 1)?.pop() {
            let db = Self::catalog_database_name(&key)?;
            if !matches!(db, "config" | "local" | "admin") {
                self.visit_collections(db, |_, _, _| {
                    Err(blocked(
                        "Move local collections before dedicating the config server",
                    ))
                })?;
            }
            start = prefix_successor(&catalog_prefix(db)?);
        }
        self.drain_registered_shard("config", row)
    }

    fn drain_registered_shard(&mut self, name: &str, mut row: Document) -> Result<Document> {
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
            "collectionsToMove":[], "ok":1.0});
        }
        if !dbs.is_empty() || !self.balancing()? {
            return Ok(
                doc! {"state":"ongoing", "remaining":{"dbs":dbs.len() as i64,
                "chunks":0_i64,"collectionsToMove":0_i64,"jumboChunks":0_i64},
                "dbsToMove":dbs, "collectionsToMove":[], "ok":1.0},
            );
        }
        self.internal_write(|tx| tx.delete("config", "shards", &key))?;
        Ok(doc! {"state":"completed", "shard":name, "ok":1.0})
    }
}
