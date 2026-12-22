//! Build the router envelope from the actual shard reply. Capture routing
//! before running a command so a successful drop still knows its target.
use super::*;

pub(crate) struct Target {
    command: &'static str,
    address: String,
    database_exists: bool,
    chunks: Option<usize>,
}

pub(crate) fn target(
    node: &Node,
    store: &Store,
    worker: &mut Worker,
    cmd: &Document,
    name: &str,
) -> Result<Option<Target>> {
    if !active() || !node.initialized() || cmd.get_bool("help") == Ok(true) {
        return Ok(None);
    }
    let name = match canonical(name) {
        "createIndexes" => "createIndexes",
        "dropIndexes" => "dropIndexes",
        "validate" => "validate",
        "collStats" => "collStats",
        "dbStats" => "dbStats",
        "drop" => "drop",
        "count" => "count",
        _ => return Ok(None),
    };
    let db = cmd.get_str("$db").unwrap_or("admin");
    let coll = cmd.values().next().and_then(Bson::as_str).unwrap_or("");
    let (address, _) = node.config_address()?;
    store.read_transaction(worker, |tx| {
        let database_exists = matches!(db, "config" | "admin")
            || tx
                .get("config", "databases", &Bson::String(db.into()))?
                .is_some();
        let mut chunks = None;
        if database_exists && !matches!(name, "count" | "drop" | "dbStats") {
            let physical;
            let collection = if tx.physical_bucket_exists(db, coll)? {
                physical = format!("{}{coll}", crate::timeseries::PREFIX);
                physical.as_str()
            } else {
                coll
            };
            if let Some(row) = tx.sharded_entry(db, collection)? {
                chunks = Some(if name == "collStats" {
                    tx.routing_chunks(&row)?.len()
                } else {
                    1
                });
            }
        }
        Ok(Some(Target {
            command: name,
            address,
            database_exists,
            chunks,
        }))
    })
}

impl Target {
    pub(crate) fn reply(self, mut reply: Document) -> Document {
        let success = reply.get_f64("ok") == Ok(1.0) || reply.get_i32("ok") == Ok(1);
        if reply.contains_key("help")
            || (matches!(self.command, "createIndexes" | "dropIndexes")
                && reply.contains_key("raw"))
            || (self.command == "dropIndexes" && !self.database_exists)
            || (!success && !matches!(self.command, "createIndexes" | "dropIndexes"))
        {
            return reply;
        }
        match self.command {
            "drop" => {
                if self.database_exists {
                    doc! {"ok":1.0}
                } else {
                    doc! {"info":"database does not exist","ok":1.0}
                }
            }
            "count" => {
                if !self.database_exists {
                    reply.insert("shards", Document::new());
                }
                reply
            }
            "collStats" => {
                let mut combined = reply.clone();
                for key in ["numOrphanDocs", "freeStorageSize", "indexBuilds"] {
                    combined.remove(key);
                }
                combined.insert("sharded", self.chunks.is_some());
                if self.chunks.is_none() {
                    combined.insert("primary", "config");
                }
                combined.insert("nchunks", self.chunks.unwrap_or(1) as i32);
                if !combined.contains_key("maxSize") {
                    combined.insert("maxSize", 0);
                }
                if !combined.contains_key("avgObjSize") {
                    combined.insert("avgObjSize", 0.0);
                }
                combined.insert("shards", doc! {"config":reply});
                combined
            }
            "validate" => {
                let mut combined = if self.chunks.is_some() {
                    doc! {"valid":reply.get_bool("valid").unwrap_or(false),"ok":1.0}
                } else {
                    reply.clone()
                };
                combined.insert("raw", doc! {"config":reply});
                combined
            }
            "dbStats" | "createIndexes" | "dropIndexes" => {
                if self.command == "createIndexes"
                    && reply.get_bool("createdCollectionAutomatically") == Ok(true)
                {
                    reply.insert("createdCollectionAutomatically", false);
                }
                let mut combined = if self.chunks.is_some() && success {
                    doc! {"ok":1.0}
                } else {
                    reply.clone()
                };
                combined.insert("raw", doc! {self.address:reply});
                combined
            }
            _ => reply,
        }
    }
}
