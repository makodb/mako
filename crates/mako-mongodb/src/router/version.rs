//! The router reports the authoritative placement. A member additionally
//! distinguishes known unsharded namespaces from unknown ones.
use super::*;
use crate::request_metadata;
use std::collections::{BTreeMap, BTreeSet};

/// A routed read of an empty namespace can install an unsharded filtering
/// entry. Explicit untracking clears one even with a local collection.
/// These observations are never consulted for routing or authorization.
#[derive(Default)]
pub(crate) struct Observed(Mutex<BTreeMap<String, bool>>);

#[derive(Default)]
pub(crate) struct Dropped {
    pub untracked: BTreeSet<String>,
    pub tracked: BTreeSet<String>,
}

impl Observed {
    const CAPACITY: usize = 8192;

    pub(crate) fn dropped(&self, change: Dropped) {
        if let Ok(mut names) = self.0.lock() {
            names.extend(change.untracked.into_iter().map(|ns| (ns, true)));
            for ns in change.tracked {
                names.remove(&ns);
            }
            while names.len() > Self::CAPACITY {
                names.pop_first();
            }
        }
    }

    pub(super) fn untracked(&self, ns: String) {
        if let Ok(mut names) = self.0.lock() {
            names.insert(ns, false);
            if names.len() > Self::CAPACITY {
                names.pop_first();
            }
        }
    }

    pub(super) fn names(&self) -> Result<BTreeMap<String, bool>> {
        self.0
            .lock()
            .map(|names| names.clone())
            .map_err(|_| crate::storage::routing::invalid())
    }

    pub(crate) fn record(&self, cmd: &Document, name: &str, routed: bool) {
        let Ok(db) = cmd.get_str("$db") else { return };
        if name == "renameCollection" {
            if let (Ok(old), Ok(mut names)) = (cmd.get_str(name), self.0.lock()) {
                names.remove(old);
            }
            return;
        }
        if name != "drop"
            && (!routed
                || unregistered(db)
                || !matches!(
                    name,
                    "find"
                        | "aggregate"
                        | "count"
                        | "distinct"
                        | "insert"
                        | "update"
                        | "delete"
                        | "findAndModify"
                        | "findandmodify"
                ))
        {
            return;
        }
        let Ok(coll) = cmd.get_str(name) else { return };
        if coll.is_empty() || db.len() + coll.len() >= 255 || coll.contains(['$', '\0']) {
            return;
        }
        let ns = format!("{db}.{coll}");
        if let Ok(mut names) = self.0.lock() {
            if routed && name == "drop" {
                names.remove(&ns);
            } else if names.insert(ns, true).is_none() && names.len() > Self::CAPACITY {
                // Bound diagnostic memory even for a client probing random names.
                names.pop_first();
            }
        }
    }

    fn get(&self, ns: &str) -> Result<Option<bool>> {
        self.0
            .lock()
            .map(|names| names.get(ns).copied())
            .map_err(|_| crate::storage::routing::invalid())
    }
}

pub(crate) fn shard_name(value: &Bson) -> Result<(&str, &str)> {
    let ns = value.as_str().ok_or_else(|| {
        let target = if active() {
            "namespace"
        } else {
            "collection name"
        };
        Error::bad_value(format!(
            "{target} has invalid type {}",
            crate::command::bson_type_name(value)
        ))
    })?;
    let db = ns.split_once('.').map_or(ns, |p| p.0);
    request_metadata::database_name(db.as_bytes())?;
    let (db, coll) = crate::data_size::split_namespace(ns)?;
    if !active() && (crate::data_size::invalid_database(db) || coll.is_empty()) {
        return Err(Error::new(
            73,
            "InvalidNamespace",
            format!("Invalid namespace specified '{ns}'"),
        ));
    }
    Ok((db, coll))
}

fn database_name(value: &Bson) -> Result<&str> {
    let path = "getDatabaseVersion.getDatabaseVersion";
    if matches!(value, Bson::Null | Bson::Undefined) {
        return Err(missing(path));
    }
    let db = value
        .as_str()
        .ok_or_else(|| wrong_type(path, value, "string"))?;
    if active() {
        validate_database(db)?;
    } else {
        crate::deployment_command::legacy_name(db.as_bytes())?;
    }
    Ok(db)
}

fn validate_database(db: &str) -> Result<()> {
    request_metadata::database_name(db.split_once('.').map_or(db, |p| p.0).as_bytes())?;
    crate::data_size::split_namespace(db)?;
    request_metadata::database_name(db.as_bytes())
}

pub(crate) fn execute(
    name: &str,
    cmd: &Document,
    raw: Option<&[u8]>,
    sequences: bool,
    member: Option<(&Node, &Store, &mut Worker)>,
) -> Result<Document> {
    let database = name == "getDatabaseVersion";
    let request = if database {
        Request::parse(cmd, raw, name, false)?
    } else {
        Request::legacy(cmd, raw, name, sequences)?
    };
    metadata::validate_fields(&request, name, database)?;
    let target = request.fields.0[0].value.as_ref();
    let (db, coll) = if database {
        (database_name(target)?, "")
    } else {
        shard_name(target)?
    };
    if request.help_requested()? {
        let message = if active() {
            help(name)
        } else {
            crate::command_listing::descriptor(name)
                .and_then(|d| d.get_str("help").ok())
                .unwrap_or("no help defined")
        };
        return Ok(doc! {"help":format!("help for: {name} {message}"),"ok":1.0});
    }
    crate::operation::set_deadline(request.options(!active())?);
    if active() {
        if request.metadata.database == b"local" {
            return Err(local_error());
        }
        request.require_admin()?;
    }
    let Some((node, store, worker)) = member.filter(|(_, store, _)| store.config_server()) else {
        return Err(if database {
            Error::new(
                20,
                "IllegalOperation",
                "getDatabaseVersion can only be run on shard servers",
            )
        } else {
            Error::new(203, "ShardingStateNotInitialized", "Cannot accept sharding commands if sharding state has not been initialized with a shardIdentity document")
        });
    };
    let full = request
        .metadata
        .command
        .get("fullMetadata")
        .map(crate::operation_command::truthy)
        .transpose()?
        .unwrap_or(false);
    if active() {
        if crate::data_size::invalid_database(db) {
            return Err(Error::new(
                73,
                "InvalidNamespace",
                format!("{db} is not a valid db name"),
            ));
        }
        return store.read_transaction(worker, |tx| {
            if !coll.is_empty() {
                return tx.shard_version(db, coll, full);
            }
            let field = if database { "dbVersion" } else { "version" };
            Ok(doc! {"primaryShard":"config",field:tx.database_version(db)?,"ok":1.0})
        });
    }
    if database {
        validate_database(db)?;
        if db.is_empty() {
            return Err(Error::new(
                28539,
                "Location28539",
                "need a valid database name",
            ));
        }
        if crate::data_size::invalid_database(db) {
            return Err(Error::new(
                13280,
                "Location13280",
                format!("invalid db name: {db}"),
            ));
        }
        return store.read_transaction(worker, |tx| tx.member_database_version(db));
    }
    let (address, _) = node.config_address()?;
    let observed = node.observed.get(&format!("{db}.{coll}"))?;
    store.read_transaction(worker, |tx| {
        tx.member_shard_version(db, coll, full, &address, observed)
    })
}
