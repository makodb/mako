//! Standalone admission and command discovery for replica-set and sharding
//! operations. Commands outside this deployment must still validate their
//! requests in the same order as the standalone MongoDB server.
use crate::{
    administrative::Request,
    ddl_request::{missing, unknown, wrong_type, wrong_types},
    error::{Error, Result},
    request_fields::Fields,
    request_metadata,
};
use bson::{doc, Bson, Document};
use std::collections::HashSet;

mod fail_point;
mod gated;
pub(crate) mod test_commands;

pub(crate) struct Command {
    pub name: &'static str,
    help: &'static str,
    admin: bool,
    secondary: bool,
}

type Member<'a> = (
    &'a crate::replica::Node,
    &'a crate::storage::Store,
    &'a mut crate::storage::Worker,
);

impl Command {
    pub fn descriptor(&self) -> Document {
        let mut entry = doc! {"help": self.help, "requiresAuth":self.name != "waitForFailPoint", "secondaryOk": self.secondary,
        "adminOnly": self.admin};
        if self.name == "listDatabasesForAllTenants" {
            entry.insert("secondaryOverrideOk", true);
        }
        entry.insert("apiVersions", Bson::Array(Vec::new()));
        entry.insert("deprecatedApiVersions", Bson::Array(Vec::new()));
        entry
    }
}

pub(crate) fn lookup(name: &str) -> Option<&'static Command> {
    COMMANDS
        .binary_search_by(|entry| entry.name.cmp(name))
        .ok()
        .map(|i| &COMMANDS[i])
}

// Public command descriptors from the pinned listCommands response, sorted by name.
#[rustfmt::skip]
pub(crate) const COMMANDS: &[Command] = &[
    Command { name: "analyze", admin: false, secondary: false, help: "Command to generate statistics for a collection for use in the optimizer." },
    Command { name: "analyzeShardKey", admin: true, secondary: true, help: "Returns metrics for evaluating a shard key for a collection." },
    Command { name: "appendOplogNote", admin: true, secondary: false, help: "Adds a no-op entry to the oplog" },
    Command { name: "cleanupOrphaned", admin: true, secondary: false, help: "no help defined" },
    Command { name: "flushRouterConfig", admin: true, secondary: true, help: "Flushes the cached routing information for a single collection, entire database (and its collections) or all databases, which would cause full reload from the config server on the next access.\nUsage:\n{flushRouterConfig: 1} flushes all databases\n{flushRouterConfig: 'db'} flushes only the given database (and its collections)\n{flushRouterconfig: 'db.coll'} flushes only the given collection" },
    Command { name: "getChangeStreamState", admin: true, secondary: false, help: "Gets the change stream state in the serverless\nUsage:\n    {getChangeStreamState: 1}" },
    Command { name: "getDatabaseVersion", admin: true, secondary: true, help: " example: { getDatabaseVersion : 'foo'  } " },
    Command { name: "getDefaultRWConcern", admin: true, secondary: true, help: "get the current read/write concern defaults being applied by this node" },
    Command { name: "getShardMap", admin: true, secondary: true, help: "lists the set of shards known to this instance" },
    Command { name: "getShardVersion", admin: true, secondary: true, help: " example: { getShardVersion : 'alleyinsider.foo'  } " },
    Command { name: "listDatabasesForAllTenants", admin: true, secondary: false, help: "{ listDatabasesForAllTenants:1, [filter: <filterObject>] [, nameOnly: true ] }\ncommand which lists databases for all tenants on this server" },
    Command { name: "mergeChunks", admin: true, secondary: false, help: "Internal command to merge a contiguous range of chunks.\nUsage: { mergeChunks: <ns>, epoch: <epoch>, bounds: [<min key>, <max key>] }" },
    Command { name: "replSetAbortPrimaryCatchUp", admin: true, secondary: true, help: "{ CmdReplSetAbortPrimaryCatchUp : 1 }\nAbort primary catch-up mode; immediately finish the transition to primary without fetching any further unreplicated writes from any other online nodes" },
    Command { name: "replSetFreeze", admin: true, secondary: true, help: "{ replSetFreeze : <seconds> }\n'freeze' state of member to the extent we can do that.  What this really means is that\nthis node will not attempt to become primary until the time period specified expires.\nYou can call again with {replSetFreeze:0} to unfreeze sooner.\nA process restart unfreezes the member also.\nhttp://dochub.mongodb.org/core/replicasetcommands" },
    Command { name: "replSetGetConfig", admin: true, secondary: true, help: "Returns the current replica set configuration{ replSetGetConfig : 1 }\nhttp://dochub.mongodb.org/core/replicasetcommands" },
    Command { name: "replSetGetRBID", admin: true, secondary: true, help: "no help defined" },
    Command { name: "replSetGetStatus", admin: true, secondary: true, help: "Report status of a replica set from the POV of this server\n{ replSetGetStatus : 1 }\nhttp://dochub.mongodb.org/core/replicasetcommands" },
    Command { name: "replSetHeartbeat", admin: true, secondary: true, help: "no help defined" },
    Command { name: "replSetInitiate", admin: true, secondary: true, help: "Initiate/christen a replica set.\nhttp://dochub.mongodb.org/core/replicasetcommands" },
    Command { name: "replSetMaintenance", admin: true, secondary: true, help: "{ replSetMaintenance : bool }\nEnable or disable maintenance mode." },
    Command { name: "replSetReconfig", admin: true, secondary: true, help: "Adjust configuration of a replica set\n{ replSetReconfig : config_object }\nhttp://dochub.mongodb.org/core/replicasetcommands" },
    Command { name: "replSetRequestVotes", admin: true, secondary: true, help: "no help defined" },
    Command { name: "replSetResizeOplog", admin: true, secondary: true, help: "Resize oplog using size (in MBs) and optionally, retention (in terms of hours)" },
    Command { name: "replSetStepDown", admin: true, secondary: true, help: "{ replSetStepDown : <seconds> }\nStep down as primary.  Will not try to reelect self for the specified time period (1 minute if no numeric secs value specified, or secs is 0).\n(If another member with same priority takes over in the meantime, it will stay primary.)\nhttp://dochub.mongodb.org/core/replicasetcommands" },
    Command { name: "replSetStepUp", admin: true, secondary: true, help: "no help defined" },
    Command { name: "replSetSyncFrom", admin: true, secondary: true, help: "{ replSetSyncFrom : \"host:port\" }\nChange who this member is syncing from. Note: This will interrupt and restart an in-progress initial sync." },
    Command { name: "replSetUpdatePosition", admin: true, secondary: true, help: "no help defined" },
    Command { name: "setChangeStreamState", admin: true, secondary: false, help: "Sets the change stream state in the serverless\nUsage:\n    {setChangeStreamState: 1, enabled: <true|false>}\nFields:\n    enabled:  enable or disable the change stream" },
    Command { name: "setDefaultRWConcern", admin: true, secondary: false, help: "set the current read/write concern defaults (cluster-wide)" },
    Command { name: "setProfilingFilterGlobally", admin: false, secondary: true, help: "updates a global filter that determines which operations are eligible for logging/profiling" },
    Command { name: "setUserWriteBlockMode", admin: false, secondary: false, help: "Set whether user write blocking is enabled" },
    Command { name: "shardingState", admin: true, secondary: true, help: "no help defined" },
    Command { name: "waitForFailPoint", admin: true, secondary: true, help: "wait for a fail point to be entered a certain number of times" },
];

impl Command {
    pub(crate) fn execute(
        &self,
        command: &Document,
        raw: Option<&[u8]>,
        sequences: bool,
    ) -> Result<Document> {
        self.execute_member(command, raw, sequences, None)
    }

    pub(crate) fn execute_member(
        &self,
        command: &Document,
        raw: Option<&[u8]>,
        sequences: bool,
        member: Option<Member<'_>>,
    ) -> Result<Document> {
        let name = self.name;
        if name == "waitForFailPoint" {
            return fail_point::execute(self, command, raw, None);
        }
        if matches!(name, "getDatabaseVersion" | "getShardVersion") {
            return crate::router::version::execute(name, command, raw, sequences, member);
        }
        if gated::handles(name) {
            return gated::execute(self, command, raw, sequences);
        }
        let basic = !matches!(
            name,
            "setDefaultRWConcern"
                | "getDefaultRWConcern"
                | "setUserWriteBlockMode"
                | "analyzeShardKey"
        );
        let request = Request::parse(command, raw, name, basic && sequences)?;
        let target = request.fields.0[0].value.as_ref();
        match name {
            "setDefaultRWConcern" | "getDefaultRWConcern" | "setUserWriteBlockMode" => {
                defaults(name, &request.fields)?;
            }
            "analyzeShardKey" => analyze(&request.fields)?,
            "mergeChunks" => {
                let ns = target.as_str().ok_or_else(|| {
                    Error::bad_value(format!(
                        "collection name has invalid type {}",
                        crate::command::bson_type_name(target)
                    ))
                })?;
                require_namespace(ns, true)?;
            }
            _ => {
                // BasicCommand uses a string argument as a collection name
                // while preparing the invocation, before help or authorization.
                if let Some(ns) = target.as_string_bytes() {
                    legacy_name(ns)?;
                }
            }
        }
        if request.help_requested()? {
            return Ok(doc! {"help":format!("help for: {name} {}",self.help),"ok":1.0});
        }
        let writes = matches!(
            name,
            "appendOplogNote" | "setDefaultRWConcern" | "cleanupOrphaned"
        );
        crate::operation::set_deadline(request.check_options(self.admin, writes)?);
        if name == "cleanupOrphaned" {
            return cleanup(&request, member);
        }
        if let Some((node, store, worker)) = member {
            if name == "replSetResizeOplog" {
                if !node.initialized() {
                    return Err(Error::new(26, "NamespaceNotFound", "oplog does not exist"));
                }
                return crate::replica::oplog::resize(store, worker, &request.fields);
            }
            return node.execute(store, worker, name, command);
        }
        match name {
            "shardingState" => Ok(doc! {"enabled":false,"ok":1.0}),
            "getShardMap" | "flushRouterConfig" => Err(Error::new(203, "ShardingStateNotInitialized", "Sharding is not enabled")),
            "mergeChunks" => Err(Error::new(203, "ShardingStateNotInitialized",
                "Cannot accept sharding commands if sharding state has not been initialized with a shardIdentity document")),
            "analyzeShardKey" => Err(Error::new(20, "IllegalOperation",
                "analyzeShardKey command is not supported on a standalone mongod")),
            "setUserWriteBlockMode" => Err(Error::new(20, "IllegalOperation",
                "setUserWriteBlockMode cannot be run on standalones")),
            "getDefaultRWConcern" | "setDefaultRWConcern" => Err(Error::new(51300,"Location51300",
                format!("'{name}' is not supported on standalone nodes."))),
            "replSetResizeOplog" => Err(Error::new(26, "NamespaceNotFound", "oplog does not exist")),
            _ => Err(Error::new(76, "NoReplicationEnabled", match name {
                "replSetInitiate" => "This node was not started with replication enabled.",
                "replSetHeartbeat" => "not running using replication",
                "appendOplogNote" => "Must have replication set up to run \"appendOplogNote\"",
                _ => "not running with --replSet",
            })),
        }
    }
}

fn defaults(name: &str, fields: &Fields<'_>) -> Result<()> {
    let mut seen = HashSet::new();
    let mut global = false;
    for field in fields.0.iter().skip(1) {
        let key = field.name.as_str();
        if key.is_some_and(|key| request_metadata::FIELDS.contains(&key)) {
            continue;
        }
        let path = format!("{name}.{}", field.name);
        match (name, key) {
            ("getDefaultRWConcern", Some("inMemory"))
            | ("setUserWriteBlockMode", Some("global")) => {
                if field.is_null() {
                    continue;
                }
                if !matches!(*field.value, Bson::Boolean(_)) {
                    return Err(wrong_type(&path, &field.value, "bool"));
                }
                global = true;
            }
            ("setUserWriteBlockMode", Some("reason")) => {
                let reason = field
                    .value
                    .as_str()
                    .ok_or_else(|| wrong_type(&path, &field.value, "string"))?;
                if !crate::replica::valid_block_reason(reason) {
                    return Err(Error::bad_value("invalid user write block reason"));
                }
            }
            ("setDefaultRWConcern", Some("defaultReadConcern")) => {
                if field.is_null() {
                    continue;
                }
                crate::read_metadata::default_concern(&field.document(&path)?)?;
            }
            ("setDefaultRWConcern", Some("defaultWriteConcern")) => {
                if field.is_null() {
                    continue;
                }
                crate::write_concern::default_concern(&field.document(&path)?)?;
            }
            _ => return Err(unknown(name, &field.name)),
        }
        field.check_duplicate(&mut seen, name)?;
    }
    if name == "setUserWriteBlockMode" && !global {
        return Err(missing("setUserWriteBlockMode.global"));
    }
    Ok(())
}

pub(crate) fn legacy_name(value: &[u8]) -> Result<()> {
    if value.contains(&0) {
        return Err(Error::new(
            73,
            "InvalidNamespace",
            "namespaces cannot have embedded null characters",
        ));
    }
    if value.starts_with(b".") {
        let mut message = b"Collection names cannot start with '.': ".to_vec();
        message.extend_from_slice(value);
        return Err(Error::from_bytes(73, "InvalidNamespace", message));
    }
    Ok(())
}

fn require_namespace(ns: &str, merge: bool) -> Result<()> {
    crate::query_controls::namespace(ns.as_bytes())?;
    let (db, collection) = ns.split_once('.').unwrap_or((ns, ""));
    if db.is_empty() || collection.is_empty() || db.chars().any(|c| " /\\\"".contains(c)) {
        let message = if merge {
            format!("Invalid namespace specified '{ns}'")
        } else {
            format!(
                "Invalid namespace: {}",
                if collection.is_empty() { db } else { ns }
            )
        };
        return Err(Error::new(73, "InvalidNamespace", message));
    }
    Ok(())
}

fn cleanup(request: &Request<'_>, member: Option<Member<'_>>) -> Result<Document> {
    // cleanupOrphaned returns legacy command failures without a numeric code.
    fn invalid(key: &str, value: &Bson, expected: &str) -> Result<Document> {
        let mut text = format!("wrong type for '{key}' field, expected {expected}, found {key}: ")
            .into_bytes();
        crate::bson_diagnostic::value(&mut text, value)?;
        Ok(doc! {"ok":0.0,"errmsg":String::from_utf8_lossy(&text).into_owned()})
    }
    let target = request.fields.0[0].value.as_ref();
    let Some(ns) = target.as_str() else {
        return invalid("cleanupOrphaned", target, "string");
    };
    require_namespace(ns, false)?;
    // This legacy command reads the first occurrence of startingFromKey.
    if let Some(field) = request
        .fields
        .0
        .iter()
        .find(|f| f.name == "startingFromKey")
    {
        let value = field.value.as_ref();
        if !matches!(value, Bson::Document(_)) {
            return invalid("startingFromKey", value, "object");
        }
    }
    let Some((node, store, worker)) =
        member.filter(|(_, store, _)| store.config_server() && !crate::router::active())
    else {
        return Ok(
            doc! {"ok":0.0, "errmsg":"server is not part of a sharded cluster or the sharding metadata is not yet initialized."},
        );
    };
    let (db, collection) = ns.split_once('.').expect("validated namespace");
    let (address, _) = node.config_address()?;
    // This deprecated command only waits. Poll new committed snapshots
    // without holding a transaction while other workers make progress.
    loop {
        crate::operation::check_wait()?;
        node.check_writable_term()?;
        let done = store.read_transaction(worker, |tx| {
            tx.orphan_wait_complete(&address, db, collection)
        })?;
        node.check_writable_term()?;
        if done {
            return Ok(doc! {"ok":1.0});
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
}

fn shard_key(key: &Document) -> Result<()> {
    if key.is_empty() {
        return Err(Error::bad_value("Shard key is empty"));
    }
    let mut hashed = false;
    for (name, direction) in key {
        if name.is_empty() {
            return Err(Error::bad_value("Field  is empty"));
        }
        if name.split('.').any(|part| part.is_empty()) {
            return Err(Error::bad_value(format!(
                "Field {name} contains empty parts"
            )));
        }
        if name.split('.').any(|part| part.starts_with('$')) {
            return Err(Error::bad_value(format!(
                "Field {name} contains parts that start with '$'"
            )));
        }
        let reason = if direction.as_str() == Some("hashed") {
            if !hashed {
                hashed = true;
                continue;
            }
            " can contain at most one 'hashed' field."
        } else if crate::key::numeric_i32(direction)? == Some(1) {
            continue;
        } else {
            "numerical fields must be set to a value of 1 (ascending)."
        };
        let mut message = b"Shard key ".to_vec();
        crate::bson_diagnostic::document(&mut message, key)?;
        message.extend_from_slice(format!("{reason} Failed to parse field {name}").as_bytes());
        return Err(Error::from_bytes(2, "BadValue", message));
    }
    Ok(())
}

fn analyze(fields: &Fields<'_>) -> Result<()> {
    let mut seen = HashSet::new();
    let mut key = false;
    for field in fields.0.iter().skip(1) {
        if field.is_null() {
            continue;
        }
        let path = format!("analyzeShardKey.{}", field.name);
        let value = field.value.as_ref();
        match field.name.as_str() {
            Some("key") => {
                let pattern = value
                    .as_document()
                    .ok_or_else(|| wrong_type(&path, value, "object"))?;
                field.check_duplicate(&mut seen, "analyzeShardKey")?;
                shard_key(pattern)?;
                key = true;
                continue;
            }
            Some("keyCharacteristics" | "readWriteDistribution") => {
                if !matches!(value, Bson::Boolean(_)) {
                    return Err(wrong_type(&path, value, "bool"));
                }
            }
            Some(option @ ("sampleRate" | "sampleSize")) => {
                let number = crate::arithmetic::as_double(value)
                    .ok_or_else(|| wrong_types(&path, value, "long, decimal, int, double"))?;
                let size = option == "sampleSize";
                let number = if size { number.trunc() } else { number };
                if number <= 0. || !size && number > 1. {
                    let relation = if number <= 0. { "> 0" } else { "<= 1" };
                    return Err(Error::bad_value(format!(
                        "BSON field '{option}' value must be {relation}, actual value '{number}'"
                    )));
                }
            }
            _ => (),
        }
        field.check_duplicate(&mut seen, "analyzeShardKey")?;
    }
    if !key {
        return Err(missing("analyzeShardKey.key"));
    }
    let first = &fields.0[0];
    let path = "analyzeShardKey.analyzeShardKey";
    if first.is_null() {
        return Err(missing(path));
    }
    let ns = first
        .value
        .as_string_bytes()
        .ok_or_else(|| wrong_type(path, &first.value, "string"))?;
    crate::query_controls::namespace(ns)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_block_mode_rejects_write_concern_after_help_before_deployment() {
        let command = COMMANDS
            .iter()
            .find(|cmd| cmd.name == "setUserWriteBlockMode")
            .unwrap();
        let mut request = doc! {"setUserWriteBlockMode":1, "global":true, "$db":"admin"};
        assert_eq!(command.execute(&request, None, false).unwrap_err().code, 20);
        request.insert("writeConcern", doc! {"w":7});
        assert_eq!(command.execute(&request, None, false).unwrap_err().code, 72);
        request.insert("help", true);
        assert!(command
            .execute(&request, None, false)
            .unwrap()
            .contains_key("help"));
    }
}
