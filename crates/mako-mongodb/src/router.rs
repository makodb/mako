//! Embedded mongos endpoint for a config server with an optional local
//! shard. Data and the authoritative catalog share storage so there is no
//! remote routing cache or stale version to refresh on this endpoint.
use crate::{
    administrative::Request,
    ddl_request::{missing, wrong_type},
    error::{Error, Result},
    replica::Node,
    storage::{routing::no_shard, Store, Worker},
};
use bson::{doc, Bson, Document};
use std::sync::Mutex;

pub(crate) mod balancing;
pub(crate) mod catalog;
pub(crate) mod chunk;
pub(crate) mod collection;
pub(crate) mod consistency;
pub(crate) mod metadata;
mod placement;
mod registration;
pub(crate) mod replacement;
pub(crate) mod reply;
pub(crate) mod reshard;
#[cfg(test)]
mod tests;
pub(crate) mod zone;

thread_local! {
    static ROUTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
pub(crate) struct Scope(bool);
impl Scope {
    pub(crate) fn enter(routed: bool) -> Self {
        Self(ROUTED.replace(routed))
    }
}
impl Drop for Scope {
    fn drop(&mut self) {
        ROUTED.set(self.0);
    }
}
pub(crate) fn active() -> bool {
    ROUTED.get()
}

pub(crate) fn protected(db: &str, name: &str) -> bool {
    matches!(
        (db, name),
        (
            "config",
            "version"
                | "shards"
                | "collections"
                | "chunks"
                | "tags"
                | "databases"
                | "settings"
                | "reshardingOperations"
        ) | ("admin", "system.version")
    )
}

fn canonical(name: &str) -> &str {
    match name {
        "enablesharding" => "enableSharding",
        "addshard" => "addShard",
        "shardcollection" => "shardCollection",
        "listshards" => "listShards",
        "moveprimary" => "movePrimary",
        "movechunk" => "moveChunk",
        "removeshard" => "removeShard",
        "ismaster" => "isMaster",
        "buildinfo" => "buildInfo",
        "findandmodify" => "findAndModify",
        "mapreduce" => "mapReduce",
        "deleteIndexes" => "dropIndexes",
        _ => name,
    }
}

pub(crate) fn command(name: &str) -> bool {
    catalog::handles(canonical(name))
}

pub(crate) fn check_name(name: &str) -> Result<()> {
    if !catalog::recognized(canonical(name)) {
        return Err(Error::new(
            59,
            "CommandNotFound",
            format!("no such cmd: {name}"),
        ));
    }
    Ok(())
}

pub(crate) fn handles(store: &Store, name: &str) -> bool {
    if active() {
        command(name)
    } else {
        store.config_server()
            && matches!(name, "shardingState" | "getShardMap" | "flushRouterConfig")
    }
}

pub(crate) fn admit(
    store: &Store,
    worker: &mut Worker,
    name: &str,
    command: &Document,
) -> Result<()> {
    if !active() {
        return Ok(());
    }
    check_name(name)?;
    let db = command.get_str("$db").unwrap_or("admin");
    if db == "local" && !self::command(name) && name != "collMod" {
        return Err(local_error());
    }
    if name == "bulkWrite"
        && command.get_array("nsInfo").is_ok_and(|entries| {
            entries.iter().any(|e| {
                e.as_document()
                    .and_then(|d| d.get_str("ns").ok())
                    .is_some_and(|s| s.starts_with("local."))
            })
        })
    {
        return Err(local_error());
    }
    if name == "renameCollection"
        && [name, "to"]
            .into_iter()
            .any(|k| command.get_str(k).is_ok_and(|s| s.starts_with("local.")))
    {
        return Err(local_error());
    }
    if !matches!(db, "admin" | "config")
        && matches!(
            name,
            "create" | "createIndexes" | "insert" | "update" | "findAndModify" | "findandmodify"
        )
        && !store.read_transaction(worker, |tx| Ok(tx.config_shard()?.is_some()))?
    {
        return Err(no_shard(db, false));
    }
    if let Some(node) = store.replica.get() {
        node.replacements.wait_ddl(canonical(name), command, db)?;
    }
    Ok(())
}
pub(crate) fn local_error() -> Error {
    Error::new(
        20,
        "IllegalOperation",
        "Can't use 'local' database through mongos",
    )
}

#[derive(Default)]
pub(crate) struct Balancer {
    rounds: Mutex<i64>,
}

impl Balancer {
    fn lock(&self) -> Result<std::sync::MutexGuard<'_, i64>> {
        self.rounds
            .lock()
            .map_err(|_| Error::new(1, "InternalError", "balancer state poisoned"))
    }

    pub(crate) fn round(&self, store: &Store, worker: &mut Worker, node: &Node) -> Result<()> {
        let (address, _) = node.config_address()?;
        let mut rounds = self.lock()?;
        if store.balance_round(worker, &address, &node.limits)? {
            *rounds = rounds.saturating_add(1);
        }
        Ok(())
    }
}

fn string<'a>(cmd: &'a Document, name: &str, key: &str) -> Result<&'a str> {
    let field = cmd
        .get(key)
        .ok_or_else(|| missing(&format!("{name}.{key}")))?;
    field
        .as_str()
        .ok_or_else(|| wrong_type(&format!("{name}.{key}"), field, "string"))
}

pub(crate) fn help(name: &str) -> &str {
    catalog::help(name)
        .or_else(|| {
            crate::command_listing::descriptor(name)?
                .get_str("help")
                .ok()
        })
        .unwrap_or("no help defined")
}

pub(crate) fn execute(
    node: &Node,
    store: &Store,
    worker: &mut Worker,
    cmd: &Document,
    raw: Option<&[u8]>,
    sequences: bool,
) -> Result<Document> {
    let key = crate::command::command_name(cmd)?;
    let name = canonical(key);
    let request = Request::parse(cmd, raw, name, sequences)?;
    let target = request.fields.0[0].value.as_ref();
    let accepts_write = matches!(
        name,
        "enableSharding"
            | "addShard"
            | "moveChunk"
            | "moveRange"
            | "removeShard"
            | "shardCollection"
            | "refineCollectionShardKey"
            | "setAllowMigrations"
            | "transitionFromDedicatedConfigServer"
            | "transitionToDedicatedConfigServer"
            | "movePrimary"
            | "changePrimary"
    );
    let mut balance = None;
    let mut refinement = None;
    let mut placement = None;
    let mut replacement = None;
    let mut reshard = None;
    match name {
        "reshardCollection" => reshard = Some(reshard::Reshard::parse(cmd)?),
        "unshardCollection"
        | "abortUnshardCollection"
        | "abortMoveCollection"
        | "abortReshardCollection"
        | "cleanupReshardCollection"
        | "commitReshardCollection" => {
            replacement = Some(replacement::Command::parse(cmd, name)?);
        }
        "moveChunk" | "moveRange" | "moveCollection" | "removeShard" => {
            placement = Some(placement::Placement::parse(cmd, name, key)?);
        }
        "shardCollection" | "mergeChunks" | "split" => {
            collection::namespace(target)?;
        }
        "clearJumboFlag" | "mergeAllChunksOnShard" => chunk::validate(name, cmd)?,
        "balancerCollectionStatus" | "configureCollectionBalancing" | "setAllowMigrations" => {
            balance = Some(balancing::Change::parse(name, cmd)?);
        }
        "refineCollectionShardKey" => {
            refinement = Some(collection::Refine::parse(cmd)?);
        }
        "transitionFromDedicatedConfigServer" | "transitionToDedicatedConfigServer" => {
            crate::ddl_request::fields(
                cmd,
                name,
                &[key, "maxTimeMS", "help", "readConcern", "writeConcern"],
            )?;
        }
        "movePrimary" | "changePrimary" => {
            string(cmd, name, "to")?;
            string(cmd, name, key)?;
        }
        "enableSharding" | "getDatabaseVersion" => {
            string(cmd, name, key)?;
        }
        _ => (),
    }
    if request.help_requested()? {
        return Ok(doc! {"help":format!("help for: {name} {}",help(name)),"ok":1.0});
    }
    if !accepts_write && cmd.contains_key("writeConcern") {
        crate::write_concern::parse(cmd)?;
    }
    crate::operation::set_deadline(request.check_options(false, accepts_write)?);
    if active() && cmd.get_str("$db") == Ok("local") {
        return Err(local_error());
    }
    if name != "isdbgrid" {
        request.require_admin()?;
    }
    if name == "isdbgrid" {
        let host = std::fs::read_to_string("/etc/hostname").unwrap_or_else(|_| "localhost".into());
        return Ok(doc! {"isdbgrid":1,"hostname":host.trim(),"ok":1.0});
    }
    if name == "replSetGetStatus" {
        return Ok(
            doc! {"info":"mongos","ok":0.0,"errmsg":"replSetGetStatus is not supported through mongos"},
        );
    }
    if let Some(change) = placement {
        return change.execute(node, store, worker, cmd);
    }
    if let Some(change) = replacement {
        return change.execute(node, store, worker);
    }
    if let Some(change) = reshard {
        return change.execute(node, store, worker);
    }
    let (address, host) = node.config_address()?;
    if name == "netstat" {
        return Ok(doc! {"configserver":address,"isdbgrid":1,"ok":1.0});
    }
    if name == "addShard" {
        return registration::add(store, worker, cmd, key, &address);
    }
    if name == "shardCollection" {
        let request = collection::ShardCollection::parse(cmd, key)?;
        store.transaction(worker, |tx| tx.shard_collection(&request))?;
        return Ok(doc! {"collectionsharded":request.ns,"ok":1.0});
    }
    if let Some(change) = balance {
        return if name == "balancerCollectionStatus" {
            store.read_transaction(worker, |tx| tx.collection_balancing(&change))
        } else {
            store.transaction(worker, |tx| tx.collection_balancing(&change))
        };
    }
    if let Some(refinement) = refinement {
        return store.transaction(worker, |tx| tx.refine(&refinement));
    }
    match name {
        "addShardToZone" | "removeShardFromZone" | "updateZoneKeyRange" => {
            let change = zone::Change::parse(name, cmd)?;
            store.transaction(worker, |tx| tx.zone(&change))?;
        }
        "split" | "mergeChunks" | "mergeAllChunksOnShard" | "clearJumboFlag" => {
            return chunk::execute(node, store, worker, name, cmd);
        }
        "shardingState" => {
            let cluster = store.read_transaction(worker, |tx| tx.verify_router(&address))?;
            return Ok(
                doc! {"enabled":true,"configServer":address,"shardName":"config","clusterId":cluster,"versions":{},"ok":1.0},
            );
        }
        "getShardMap" => {
            return Ok(
                doc! {"map":{"config":&address},"hosts":{host:"config"},"connStrings":{address:"config"},"ok":1.0},
            )
        }
        "listShards" => {
            let shards: Vec<_> = store
                .read_transaction(worker, |tx| tx.config_shard())?
                .into_iter()
                .collect();
            return Ok(doc! {"shards":shards,"ok":1.0});
        }
        "transitionFromDedicatedConfigServer" => {
            store.transaction(worker, |tx| tx.activate_shard(&address))?;
        }
        "transitionToDedicatedConfigServer" => {
            if store
                .read_transaction(worker, |tx| tx.config_shard())?
                .is_none()
            {
                return Err(Error::new(
                    70,
                    "ShardNotFound",
                    "Shard config does not exist",
                ));
            }
            return Err(Error::new(
                20,
                "IllegalOperation",
                "Operation not allowed because it would remove the last shard",
            ));
        }
        "flushRouterConfig" => {
            if !matches!(
                target,
                Bson::String(_)
                    | Bson::Boolean(_)
                    | Bson::Int32(_)
                    | Bson::Int64(_)
                    | Bson::Double(_)
                    | Bson::Decimal128(_)
            ) {
                return Err(Error::new(
                    13111,
                    "Location13111",
                    format!(
                        "wrong type for field (flushRouterConfig) {} != string",
                        crate::command::bson_type_name(target)
                    ),
                ));
            }
            store.read_transaction(worker, |tx| tx.verify_router(&address))?;
            return Ok(doc! {"flushed":true,"ok":1.0});
        }
        "enableSharding" => {
            let db = string(cmd, name, key)?;
            let primary = cmd
                .get("primaryShard")
                .filter(|v| !matches!(v, Bson::Null | Bson::Undefined))
                .map(|_| string(cmd, name, "primaryShard"))
                .transpose()?;
            store.transaction(worker, |tx| tx.assign_database(db, primary))?;
        }
        "getDatabaseVersion" | "getShardVersion" => {
            let ns = target.as_str().ok_or_else(|| {
                Error::bad_value(format!(
                    "namespace has invalid type {}",
                    crate::command::bson_type_name(target)
                ))
            })?;
            let (db, coll) = if name == "getShardVersion" {
                ns.split_once('.').unwrap_or((ns, ""))
            } else {
                (ns, "")
            };
            if !coll.is_empty() {
                return store.read_transaction(worker, |tx| {
                    tx.shard_version(db, coll, cmd.get_bool("fullMetadata") == Ok(true))
                });
            }
            let version = store.read_transaction(worker, |tx| tx.database_version(db))?;
            let field = if name == "getDatabaseVersion" {
                "dbVersion"
            } else {
                "version"
            };
            return Ok(doc! {"primaryShard":"config",field:version,"ok":1.0});
        }
        "movePrimary" | "changePrimary" => {
            let db = string(cmd, name, key)?;
            if string(cmd, name, "to")?.is_empty() {
                return Err(Error::new(4, "NoSuchKey", "Shard ID cannot be empty"));
            }
            if matches!(db, "admin" | "config") {
                return Err(Error::new(
                    72,
                    "InvalidOptions",
                    format!(
                        "cannot {} primary of internal database {db}",
                        if name == "changePrimary" {
                            "change"
                        } else {
                            "move"
                        }
                    ),
                ));
            }
            store.read_transaction(worker, |tx| tx.database_version(db))?;
            return Err(Error::new(20,"IllegalOperation","Cannot migrate data in a cluster before a second shard has been successfully added"));
        }
        "balancerStatus" => {
            let term = node.term()?;
            let rounds = node.balancer.lock()?;
            let enabled = store.read_transaction(worker, |tx| tx.balancing())?;
            return Ok(
                doc! {"mode":if enabled {"full"} else {"off"},"inBalancerRound":false,"numBalancerRounds":*rounds,"term":term,"ok":1.0},
            );
        }
        "balancerStart" | "balancerStop" => {
            let _round = node.balancer.lock()?;
            store.transaction(worker, |tx| tx.set_balancing(name == "balancerStart"))?;
        }
        _ => return Err(Error::unsupported("router command not implemented")),
    }
    Ok(doc! {"ok":1.0})
}
