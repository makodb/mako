//! Read member and router version replies from a consistent catalog snapshot.
use super::*;
use std::collections::BTreeMap;

const ZERO: Timestamp = Timestamp {
    time: 0,
    increment: 0,
};

struct Version {
    high: Timestamp,
    epoch: ObjectId,
    timestamp: Timestamp,
    ranges: Vec<Document>,
}

impl Version {
    fn new(row: &Document, ranges: Vec<Document>) -> Result<Self> {
        let high = ranges
            .iter()
            .filter_map(|c| c.get_timestamp("lastmod").ok())
            .max_by_key(|t| (t.time, t.increment))
            .ok_or_else(invalid)?;
        Ok(Self {
            high,
            epoch: row.get_object_id("lastmodEpoch").map_err(|_| invalid())?,
            timestamp: row.get_timestamp("timestamp").map_err(|_| invalid())?,
            ranges,
        })
    }

    fn chunks(self) -> Result<Vec<Bson>> {
        self.ranges
            .into_iter()
            .map(|mut c| {
                Ok(Bson::Array(vec![
                    c.remove("min").ok_or_else(invalid)?,
                    c.remove("max").ok_or_else(invalid)?,
                ]))
            })
            .collect()
    }
}

impl DocumentTransaction<'_> {
    pub(crate) fn shard_version(&mut self, db: &str, coll: &str, full: bool) -> Result<Document> {
        self.database_version(db)?;
        let row = self.routing_entry(db, coll)?.ok_or_else(|| {
            Error::new(
                26,
                "NamespaceNotFound",
                format!("Collection {db}.{coll} does not have a routing table."),
            )
        })?;
        let v = Version::new(&row, self.routing_chunks(&row)?)?;
        let mut out = doc! {"version":v.high,"versionEpoch":v.epoch,"versionTimestamp":v.timestamp};
        if full {
            out.insert("chunks", v.chunks()?);
        }
        out.insert("ok", 1.0);
        Ok(out)
    }

    pub(crate) fn member_database_version(&mut self, db: &str) -> Result<Document> {
        let Some(row) = self.get("config", "databases", &Bson::String(db.into()))? else {
            return Ok(doc! {"dbVersion":{},"ok":1.0});
        };
        Ok(
            doc! {"dbVersion":row.get_document("version").map_err(|_| invalid())?,
            "isPrimaryShardForDb":row.get_str("primary")==Ok("config"),"ok":1.0},
        )
    }

    pub(crate) fn member_shard_version(
        &mut self,
        db: &str,
        coll: &str,
        full: bool,
        address: &str,
        observed: Option<bool>,
    ) -> Result<Document> {
        let mut out = doc! {"configServer":address};
        let mut info = Document::new();
        if let Some(row) = self.routing_entry(db, coll)? {
            let v = Version::new(&row, self.routing_chunks(&row)?)?;
            out.insert("global", v.high);
            if full && row.get_bool("unsplittable") != Ok(true) {
                // The config shard owns every range in this profile.
                info = doc! {
                    "collVersion":v.high, "collVersionEpoch":v.epoch, "collVersionTimestamp":v.timestamp,
                    "shardVersion":v.high, "shardVersionEpoch":v.epoch, "shardVersionTimestamp":v.timestamp,
                    "keyPattern":row.get_document("key").map_err(|_| invalid())?, "chunks":v.chunks()?
                };
            }
        } else {
            let present = validate_database(db).is_ok()
                && (self.catalog_entry(db, coll)?.is_some()
                    || self.view_definition(db, coll)?.is_some());
            if observed.unwrap_or(present) {
                out.insert("global", ZERO);
            } else {
                out.insert("global", "UNKNOWN");
            }
        }
        if full {
            out.insert("metadata", info);
        }
        out.insert("ok", 1.0);
        Ok(out)
    }

    pub(crate) fn known_database(&mut self, db: &str) -> Result<bool> {
        Ok(matches!(db, "config" | "admin")
            || self
                .get("config", "databases", &Bson::String(db.into()))?
                .is_some())
    }

    /// DDL must check registration in the same snapshot that it is about
    /// to change. A physical database can predate its routing entry.
    pub(crate) fn require_routed_database(&mut self, db: &str) -> Result<()> {
        if crate::router::active() && !self.known_database(db)? {
            return Err(Error::new(
                26,
                "NamespaceNotFound",
                format!("database {db} not found"),
            ));
        }
        Ok(())
    }

    /// Database removal clears tracked filtering metadata. Untracked
    /// namespaces retain their zero placement version until eviction.
    pub(crate) fn dropped_versions(&mut self, db: &str) -> Result<crate::router::version::Dropped> {
        let mut change = crate::router::version::Dropped::default();
        if !matches!(self.placement, Placement::ConfigServer) || crate::router::unregistered(db) {
            return Ok(change);
        }
        let prefix = format!("{db}.");
        self.visit_collections(db, |_, coll, _| {
            change.untracked.insert(format!("{prefix}{coll}"));
            Ok(())
        })?;
        for view in self.view_definitions(db)?.keys() {
            change.untracked.insert(format!("{prefix}{view}"));
        }
        for row in self.routing_rows("collections", |r| {
            r.get_str("_id").is_ok_and(|n| n.starts_with(&prefix))
        })? {
            replacement::idle(&row)?;
            change
                .tracked
                .insert(row.get_str("_id").map_err(|_| invalid())?.to_owned());
        }
        Ok(change)
    }

    pub(crate) fn placement_versions(
        &mut self,
        observed: &BTreeMap<String, bool>,
    ) -> Result<Document> {
        let mut versions = Document::new();
        let zero = doc! {"placementVersion":ZERO,"timestamp":ZERO};
        let mut start = vec![0];
        while let Some(db) = self.next_catalog_database(&start)? {
            self.visit_collections(&db, |_, name, _| {
                versions.insert(format!("{db}.{name}"), zero.clone());
                Ok(())
            })?;
            for view in self.view_definitions(&db)?.keys() {
                versions.insert(format!("{db}.{view}"), zero.clone());
            }
            start = prefix_successor(&catalog_prefix(&db)?);
        }

        for (ns, known) in observed {
            if *known {
                versions.insert(ns, zero.clone());
            } else {
                versions.remove(ns);
            }
        }
        // Track only the high-water mark per UUID. A shardingState read
        // doesn't need a sorted copy of the chunk map for every collection.
        let mut highest: BTreeMap<[u8; 16], Timestamp> = BTreeMap::new();
        let mut after = None;
        loop {
            crate::session_cache::check_interrupt()?;
            let batch = self.scan("config", "chunks", after.as_deref(), 64)?;
            let done = batch.len() < 64;
            for (key, row) in batch {
                let time = row.get_timestamp("lastmod").map_err(|_| invalid())?;
                let entry = highest.entry(round::uuid(&row)?).or_insert(ZERO);
                if (time.time, time.increment) > (entry.time, entry.increment) {
                    *entry = time;
                }
                after = Some(key);
            }
            if done {
                break;
            }
        }
        for row in self.routing_rows("collections", |_| true)? {
            let ns = row.get_str("_id").map_err(|_| invalid())?;
            let stamp = row.get_timestamp("timestamp").map_err(|_| invalid())?;
            let high = highest.get(&round::uuid(&row)?).ok_or_else(invalid)?;
            versions.insert(ns, doc! {"placementVersion":*high,"timestamp":stamp});
        }
        Ok(versions)
    }
}
