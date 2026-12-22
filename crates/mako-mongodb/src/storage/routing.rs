//! Placement rows live alongside user collections. Creating or dropping a
//! database updates both catalogs in a single storage transaction.
use super::*;
use bson::{Timestamp, Uuid};

/// Unsharded namespaces and physical identities verified on the paired member.
pub(crate) type PeerCollections = BTreeMap<String, [u8; 16]>;

mod balancing;
pub(super) use balancing::catalog_balancing;
mod chunks;
mod consistency;
mod distribution;
pub(crate) mod evacuation;
mod history;
mod jumbo;
pub(crate) mod movement;
mod owners;
pub(crate) mod partition;
mod refine;
pub(crate) mod replacement;
mod reshard;
mod retirement;
mod round;
mod sharded;
mod vector;
mod versions;
mod zone;

pub(crate) fn invalid() -> Error {
    Error::new(
        93,
        "InvalidReplicaSetConfig",
        "inconsistent config server identity",
    )
}

fn sorted_ranges(mut rows: Vec<Document>) -> Result<Vec<Document>> {
    let _binary = crate::collation::Collation::default().enter();
    for row in &rows {
        let lo = row.get_document("min").map_err(|_| invalid())?;
        let hi = row.get_document("max").map_err(|_| invalid())?;
        if !crate::compare::compare_documents(lo, hi)?.is_lt() {
            return Err(invalid());
        }
    }
    let mut failure = None;
    rows.sort_by(|a, b| {
        crate::compare::compare(&a["min"], &b["min"]).unwrap_or_else(|e| {
            failure = Some(e);
            std::cmp::Ordering::Equal
        })
    });
    if let Some(error) = failure {
        return Err(error);
    }
    Ok(rows)
}

pub(crate) fn no_shard(db: &str, requested: bool) -> Error {
    let reason = if requested {
        "Selected primary shard for new database does not exist"
    } else {
        "No non-draining shard found"
    };
    Error::new(
        70,
        "ShardNotFound",
        format!("Database {db} could not be created :: caused by :: {reason}"),
    )
}

impl DocumentTransaction<'_> {
    pub(crate) fn init_router(&mut self, address: &str) -> Result<()> {
        let id = ObjectId::new();
        self.insert(
            "admin",
            "system.version",
            &doc! {"_id":"featureCompatibilityVersion","version":"8.0"},
        )?;
        self.insert("admin", "system.version", &doc! {"_id":"shardIdentity","shardName":"config","clusterId":id, "configsvrConnectionString":address})?;
        self.insert("config", "version", &doc! {"_id":1, "clusterId":id})?;
        for name in [
            "collections",
            "databases",
            "chunks",
            "shards",
            "tags",
            "settings",
        ] {
            self.create_collection("config", name)?;
        }
        self.init_history_catalog()?;
        self.create_empty_indexes(
            "config",
            "shards",
            &[doc! {"v":2,"key":{"host":1},"name":"host_1","unique":true}],
        )?;
        self.create_empty_indexes("config","chunks", &[
            doc! {"v":2,"key":{"uuid":1,"min":1},"name":"uuid_1_min_1","unique":true},
            doc! {"v":2,"key":{"uuid":1,"shard":1,"min":1},"name":"uuid_1_shard_1_min_1","unique":true},
            doc! {"v":2,"key":{"uuid":1,"lastmod":1},"name":"uuid_1_lastmod_1","unique":true},
            doc! {"v":2,"key":{"uuid":1,"shard":1,"onCurrentShardSince":1},"name":"uuid_1_shard_1_onCurrentShardSince_1"}
        ])?;
        self.create_empty_indexes(
            "config",
            "tags",
            &[
                doc! {"v":2,"key":{"ns":1,"min":1},"name":"ns_1_min_1","unique":true},
                doc! {"v":2,"key":{"ns":1,"tag":1},"name":"ns_1_tag_1"},
            ],
        )
    }

    pub(crate) fn verify_router(&mut self, address: &str) -> Result<ObjectId> {
        let id = self
            .get("config", "version", &Bson::Int32(1))?
            .ok_or_else(invalid)?
            .get_object_id("clusterId")
            .map_err(|_| invalid())?;
        let identity = self
            .get(
                "admin",
                "system.version",
                &Bson::String("shardIdentity".into()),
            )?
            .ok_or_else(invalid)?;
        if identity.get_object_id("clusterId") != Ok(id)
            || identity.get_str("shardName") != Ok("config")
            || identity.get_str("configsvrConnectionString") != Ok(address)
            || self
                .config_shard()?
                .is_some_and(|shard| shard.get_str("host") != Ok(address))
        {
            return Err(invalid());
        }
        Ok(id)
    }

    pub(crate) fn config_shard(&mut self) -> Result<Option<Document>> {
        self.get("config", "shards", &Bson::String("config".into()))
    }

    pub(crate) fn registered_shards(&mut self) -> Result<Vec<Document>> {
        let rows = self.scan("config", "shards", None, 3)?;
        if rows.len() > 2 {
            return Err(invalid());
        }
        Ok(rows.into_iter().map(|(_, row)| row).collect())
    }

    pub(crate) fn register_data_shard(&mut self, address: &str, name: &str) -> Result<()> {
        if self.config_shard()?.is_none() {
            return Err(Error::unsupported(
                "activate the config shard before adding a peer",
            ));
        }
        for shard in self.registered_shards()? {
            let id = shard.get_str("_id").map_err(|_| invalid())?;
            if id != "config" || id == name {
                if id == name && shard.get_str("host") == Ok(address) {
                    return Ok(());
                }
                return Err(Error::new(
                    20,
                    "IllegalOperation",
                    "conflicting shard membership",
                ));
            }
        }
        let at = self.clock.timestamp()?;
        let row = doc! {"_id":name, "host":address, "state":1, "topologyTime":at};
        self.internal_write(|tx| tx.insert("config", "shards", &row))?;
        Ok(())
    }

    pub(crate) fn publish_shard_config(&mut self, version: i32) -> Result<()> {
        let Some(mut shard) = self.config_shard()? else {
            return Ok(());
        };
        if shard.get_i64("replSetConfigVersion") != Ok(i64::from(version)) {
            shard.insert("replSetConfigVersion", i64::from(version));
            self.internal_write(|tx| {
                tx.delete("config", "shards", &Bson::String("config".into()))?;
                tx.insert("config", "shards", &shard)?;
                Ok(())
            })?;
        }
        Ok(())
    }

    pub(crate) fn activate_shard(&mut self, address: &str) -> Result<()> {
        if self.config_shard()?.is_none() {
            let at = self.clock.timestamp()?;
            self.internal_write(|tx| tx.insert("config", "shards", &doc! {"_id":"config","host":address,"state":1,"topologyTime":at,"replSetConfigVersion":-1_i64}))?;
        }
        Ok(())
    }

    pub(crate) fn check_rename_target(
        &mut self,
        source: (&str, &str),
        (db, name): (&str, &str),
        drop_target: bool,
    ) -> Result<()> {
        if crate::router::active() {
            self.require_routed_database(source.0)?;
            if db != source.0 {
                if !drop_target && self.catalog_entry(db, name)?.is_some() {
                    return Err(Error::new(
                        48,
                        "NamespaceExists",
                        format!("Target collection {db}.{name} exists but dropTarget is not set"),
                    ));
                }
                if self.routing_entry(source.0, source.1)?.is_some() {
                    return Err(sharded::cross_database_rename(source));
                }
                self.require_routed_database(db)?;
            }
        }
        Ok(())
    }

    pub(super) fn route_database(&mut self, db: &str) -> Result<()> {
        if matches!(self.placement, Placement::ConfigServer)
            && crate::router::active()
            && !matches!(db, "admin" | "config" | "local")
        {
            self.assign_database(db, None)?;
        }
        Ok(())
    }

    /// Resolve both the shard name and its canonical set address in one
    /// catalog snapshot. Never turn an unknown primary into a local read.
    pub(crate) fn remote_database(&mut self, db: &str) -> Result<Option<(String, String)>> {
        if matches!(db, "admin" | "config" | "local") {
            return Ok(None);
        }
        let Some(row) = self.get("config", "databases", &Bson::String(db.into()))? else {
            return Ok(None);
        };
        let id = row.get_str("primary").map_err(|_| invalid())?;
        if id == "config" {
            return Ok(None);
        }
        let shard = self
            .get("config", "shards", &Bson::String(id.into()))?
            .ok_or_else(invalid)?;
        Ok(Some((
            id.into(),
            shard.get_str("host").map_err(|_| invalid())?.into(),
        )))
    }

    /// Resolve a new database before forwarding its first write. The
    /// ordinary local storage path must never assign a remote owner.
    pub(crate) fn new_remote_primary(&mut self, db: &str) -> Result<Option<(String, String)>> {
        if self
            .config_shard()?
            .is_some_and(|row| row.get_bool("draining") != Ok(true))
            || self.known_database(db)?
        {
            return Ok(None);
        }
        for row in self.registered_shards()? {
            let name = row.get_str("_id").map_err(|_| invalid())?;
            if name != "config"
                && row.get_i32("state") == Ok(1)
                && row.get_bool("draining") != Ok(true)
            {
                return Ok(Some((
                    name.into(),
                    row.get_str("host").map_err(|_| invalid())?.into(),
                )));
            }
        }
        Ok(None)
    }

    pub(crate) fn enable_database(&mut self, db: &str, primary: Option<&str>) -> Result<()> {
        if primary.is_none() && !matches!(db, "config" | "admin" | "local") {
            if self.known_database(db)? {
                return Ok(());
            }
            if let Some((name, _)) = self.new_remote_primary(db)? {
                return self.assign_database(db, Some(&name));
            }
        }
        self.assign_database(db, primary)
    }

    pub(crate) fn assign_database(&mut self, db: &str, primary: Option<&str>) -> Result<()> {
        if db == "config" {
            return Ok(());
        }
        crate::request_metadata::database_name(db.as_bytes())?;
        if db.contains('$') || crate::request_metadata::validate_database(db.as_bytes()).is_err() {
            return Err(Error::new(
                73,
                "InvalidNamespace",
                format!("Database {db} could not be created :: caused by :: Invalid db name specified: {db}"),
            ));
        }
        if ["admin", "config", "local"]
            .iter()
            .any(|s| s.eq_ignore_ascii_case(db))
        {
            return Err(Error::new(72,"InvalidOptions", format!("Database {db} could not be created :: caused by :: Cannot manually create database '{db}'")));
        }
        let selected = if let Some(s) = primary {
            let shards = self.registered_shards()?;
            if shards.is_empty() {
                return Err(no_shard(db, true));
            }
            if s.is_empty() {
                return Err(Error::bad_value(format!(
                    "Database {db} could not be created :: caused by :: invalid shard name: "
                )));
            }
            let mut match_name = None;
            for shard in shards {
                let address = shard.get_str("host").map_err(|_| invalid())?;
                let id = shard.get_str("_id").map_err(|_| invalid())?;
                if shard.get_i32("state") != Ok(1) || shard.get_bool("draining") == Ok(true) {
                    continue;
                }
                if s == id
                    || s == address
                    || address.split_once('/').is_some_and(|(_, host)| host == s)
                {
                    match_name = Some(id.to_owned());
                    break;
                }
            }
            match_name.ok_or_else(|| {
                Error::new(
                    70,
                    "ShardNotFound",
                    format!(
                        "Database {db} could not be created :: caused by :: Shard {s} not found"
                    ),
                )
            })?
        } else {
            let config = self
                .config_shard()?
                .filter(|s| s.get_bool("draining") != Ok(true))
                .ok_or_else(|| no_shard(db, false))?;
            config.get_str("_id").map_err(|_| invalid())?.to_owned()
        };
        if let Some(row) = self.get("config", "databases", &Bson::String(db.to_owned()))? {
            let current = row.get_str("primary").map_err(|_| invalid())?;
            if current != selected {
                return Err(Error::new(
                    20,
                    "IllegalOperation",
                    format!("Database {db} already has primary shard {current}"),
                ));
            }
            return Ok(());
        }
        // A case-insensitive claim shares the commit with the ordinary
        // catalog entry. Releasing the database releases both keys.
        let folded = case_key(db);
        if let Some(current) = self.inner.get(self.table, &folded)? {
            let old = std::str::from_utf8(&current).map_err(|_| invalid())?;
            return Err(Error::new(13297, "DatabaseDifferCase", format!("Database {db} could not be created :: caused by :: can't have 2 databases that just differ on case  have: {old} want to add: {db}")));
        }
        self.inner.put(self.table, &folded, db.as_bytes())?;
        let at = self.clock.timestamp()?;
        let version = doc! {"uuid":Uuid::new(),"timestamp":at,"lastMod":1};
        self.record_owner(db, None, at, Some(&selected))?;
        self.internal_write(|tx| {
            tx.insert(
                "config",
                "databases",
                &doc! {"_id":db,"primary":selected,"version":version},
            )
        })?;
        Ok(())
    }

    pub(super) fn drop_routing_database(&mut self, db: &str) -> Result<()> {
        if matches!(db, "admin" | "config" | "local") {
            return Err(Error::new(
                20,
                "IllegalOperation",
                format!("Cannot drop the {db} database"),
            ));
        }
        let prefix = format!("{db}.");
        let mut rows = self.routing_rows("collections", |r| {
            r.get_str("_id").is_ok_and(|n| n.starts_with(&prefix))
        })?;
        // Database drops retire placements in namespace order. A scan
        // of local records alone would expose their creation order.
        rows.sort_unstable_by(|a, b| a.get_str("_id").ok().cmp(&b.get_str("_id").ok()));
        for row in rows {
            let coll = &row.get_str("_id").map_err(|_| invalid())?[prefix.len()..];
            self.drop_routing_collection(db, coll)?;
        }
        self.drop_zones(|ns| ns.starts_with(&prefix))?;
        if self.internal_write(|tx| tx.delete("config", "databases", &Bson::String(db.into())))? {
            self.record_placement(db, None, self.clock.timestamp()?, false)?;
            self.inner.delete(self.table, &case_key(db))?;
        }
        Ok(())
    }

    pub(crate) fn database_version(&mut self, db: &str) -> Result<Document> {
        crate::request_metadata::database_name(db.as_bytes())?;
        if matches!(db, "config" | "admin") {
            return Ok(
                doc! {"uuid":Uuid::new(),"timestamp":Timestamp{time:0,increment:0},"lastMod":0},
            );
        }
        self.get("config", "databases", &Bson::String(db.into()))?
            .ok_or_else(|| Error::new(26, "NamespaceNotFound", format!("database {db} not found")))?
            .get_document("version")
            .cloned()
            .map_err(|_| invalid())
    }

    pub(crate) fn balancing(&mut self) -> Result<bool> {
        Ok(self
            .get("config", "settings", &Bson::String("balancer".into()))?
            .is_none_or(|d| d.get_str("mode") != Ok("off")))
    }

    pub(crate) fn set_balancing(&mut self, enabled: bool) -> Result<()> {
        self.internal_write(|tx| {
            for (id, mut change) in [
                (
                    "balancer",
                    doc! {"mode":if enabled {"full"} else {"off"},"stopped":!enabled},
                ),
                ("automerge", doc! {"enabled":enabled}),
            ] {
                let key = Bson::String(id.into());
                if let Some(mut previous) = tx.get("config", "settings", &key)? {
                    previous.extend(change);
                    change = previous;
                    tx.delete("config", "settings", &key)?;
                }
                change.insert("_id", key);
                tx.insert("config", "settings", &change)?;
            }
            Ok(())
        })
    }
}

fn case_key(db: &str) -> Vec<u8> {
    let mut key = b"\x10database\0".to_vec();
    key.extend(db.bytes().map(|c| c.to_ascii_lowercase()));
    key
}
