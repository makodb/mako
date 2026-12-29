//! Opt-in replica set. A local voter and a fixed Mako Raft group share
//! command validation, operation logging and session state.
use crate::{
    error::{Error, Result},
    storage::{Store, Worker},
};
use bson::{doc, oid::ObjectId, Bson, DateTime, Document, Timestamp};
use std::{
    net::SocketAddr,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Condvar, Mutex, MutexGuard,
    },
    time::{Duration, Instant},
};
mod clock;
pub(crate) use clock::Periodic;
mod concern;
mod config;
mod defaults;
mod discovery;
pub(crate) use discovery::standalone as standalone_hello;
mod election;
use election::Role;
mod group;
pub(crate) mod metrics;
pub(crate) mod oplog;
pub(crate) mod participant;
pub(crate) mod peers;
mod read;
#[cfg(test)]
mod tests;

thread_local! {
    static MEMBER: std::cell::Cell<Option<i64>> = const {std::cell::Cell::new(None)};
    static POSITION: std::cell::Cell<Option<u64>> = const {std::cell::Cell::new(None)};
}

// The generic field validators are also used by the protocol-only endpoint.
// Keep deployment-specific validation scoped to this synchronous invocation.
pub(crate) fn active() -> bool {
    MEMBER.get().is_some()
}
pub(crate) fn acknowledgment_position(index: u64) {
    if active() {
        POSITION.set(Some(index));
    }
}

pub(crate) struct Scope(Option<i64>, Option<u64>);
impl Scope {
    pub(crate) fn enter(node: &Node) -> Self {
        Self(MEMBER.replace(Some(node.signed_term())), POSITION.take())
    }
}
impl Drop for Scope {
    fn drop(&mut self) {
        MEMBER.set(self.0);
        POSITION.set(self.1);
    }
}

const COLLECTION: &str = "system.replset";
pub(crate) const OPLOG: &str = "oplog.rs";

pub(crate) fn valid_block_reason(reason: &str) -> bool {
    matches!(
        reason,
        "Unspecified" | "ClusterToClusterMigrationInProgress" | "DiskUseThresholdExceeded"
    )
}

pub(crate) fn writable(db: &str, name: &str) -> Result<()> {
    if matches!(
        (db, name),
        ("local", OPLOG | COLLECTION) | ("config", "transactions" | "system.preimages")
    ) {
        return Err(Error::new(
            20,
            "IllegalOperation",
            format!("Cannot modify replica set collection {db}.{name} directly"),
        ));
    }
    Ok(())
}

pub(crate) struct Node {
    name: String,
    config_server: bool,
    pub(crate) shard_peer: Option<crate::router::peer::Peer>,
    pub(crate) balancer: crate::router::Balancer,
    pub(crate) observed: crate::router::version::Observed,
    pub(crate) replacements: crate::router::replacement::Coordinator,
    address: SocketAddr,
    peers: Option<peers::Peers>,
    process: ObjectId,
    started: Instant,
    topology: Mutex<Topology>,
    changed: Condvar,
    applied: AtomicU64,
    clock: Arc<crate::update_value::Clock>,
    readers: read::Readers,
    log_term: std::sync::atomic::AtomicI64,
    pub(crate) oplog: oplog::State,
    pub(crate) participants: participant::Registry,
    #[cfg(any(test, feature = "test-memory"))]
    pub(crate) history: crate::storage::history::History,
    pub(crate) metrics: metrics::Metrics,
    defaults: Mutex<defaults::Defaults>,
    pub(crate) query_settings: crate::query_settings::Catalog,
    pub(crate) sampler: crate::query_sampling::Sampler,
    pub(crate) user_writes_blocked: AtomicBool,
    pub(crate) read_limit: crate::cluster_parameters::ReadLimit,
    pub(crate) image_metrics: crate::storage::ttl::ImageMetrics,
    pub(crate) limits: Arc<crate::parameters::Limits>,
}

#[derive(Default)]
struct Topology {
    group: group::Progress,
    counter: i64,
    member: Option<Arc<Member>>,
    role: Role,
}

struct Member {
    config: Document,
    set_id: ObjectId,
    term: i32,
    version: i32,
    member: i32,
    host: String,
    priority: f64,
    election: Timestamp,
    election_reason: &'static str,
    previous: Timestamp,
}

fn invalid_state() -> Error {
    Error::new(
        93,
        "InvalidReplicaSetConfig",
        "invalid persisted replica set configuration",
    )
}
fn uninitialized() -> Error {
    Error::new(
        94,
        "NotYetInitialized",
        "no replset config has been received",
    )
}

impl Member {
    fn new(
        node: &Node,
        config: Document,
        election: Timestamp,
        previous: Timestamp,
    ) -> Result<Self> {
        let member = config
            .get_array("members")
            .ok()
            .filter(|m| m.len() == node.voters())
            .and_then(|a| a[node.local_index()].as_document())
            .ok_or_else(invalid_state)?;
        let settings = config
            .get_document("settings")
            .map_err(|_| invalid_state())?;
        let get = |key| config.get_i32(key).map_err(|_| invalid_state());
        Ok(Self {
            set_id: settings
                .get_object_id("replicaSetId")
                .map_err(|_| invalid_state())?,
            term: get("term")?,
            version: get("version")?,
            member: member.get_i32("_id").map_err(|_| invalid_state())?,
            host: member
                .get_str("host")
                .map_err(|_| invalid_state())?
                .to_owned(),
            priority: member.get_f64("priority").map_err(|_| invalid_state())?,
            config,
            election,
            election_reason: "electionTimeout",
            previous,
        })
    }
    fn op_time(&self, t: Timestamp) -> Document {
        doc! {"ts":t,"t":i64::from(self.term)}
    }
    fn settings(&self) -> &Document {
        self.config.get_document("settings").unwrap()
    }
}

impl Node {
    pub(crate) fn open(
        store: &Store,
        name: String,
        address: SocketAddr,
        limits: Arc<crate::parameters::Limits>,
        oplog: oplog::Options,
        peers: Option<peers::Peers>,
    ) -> Result<Self> {
        if peers.is_some() != store.group().is_some()
            || peers
                .as_ref()
                .is_some_and(|p| p.client_address(p.local) != Some(address))
        {
            return Err(invalid_state());
        }
        let node = Self {
            name,
            config_server: store.config_server(),
            shard_peer: None,
            balancer: Default::default(),
            observed: Default::default(),
            replacements: Default::default(),
            address,
            peers,
            process: ObjectId::new(),
            started: Instant::now(),
            topology: Mutex::default(),
            changed: Condvar::new(),
            applied: AtomicU64::new(0),
            clock: store.replica_clock(),
            readers: read::Readers::default(),
            log_term: std::sync::atomic::AtomicI64::new(0),
            oplog: oplog::State::new(store, oplog),
            participants: participant::Registry::default(),
            #[cfg(any(test, feature = "test-memory"))]
            history: Default::default(),
            metrics: metrics::Metrics::default(),
            defaults: Mutex::default(),
            query_settings: Default::default(),
            sampler: Default::default(),
            user_writes_blocked: AtomicBool::new(false),
            read_limit: Default::default(),
            image_metrics: Default::default(),
            limits,
        };
        let mut worker = store.attach_worker()?;
        if node.peers.is_some() {
            node.sync_group(store, &mut worker)?;
            return Ok(node);
        }
        let saved = store.transaction(&mut worker, |tx| {
            let mut configs = tx.scan("local", COLLECTION, None, 2)?;
            let previous = tx.restore_replica_time()?;
            let Some((_, mut config)) = configs.pop() else {
                if previous.is_some() {
                    return Err(invalid_state());
                }
                return Ok(None);
            };
            if !configs.is_empty()
                || config.get_str("_id") != Ok(node.name.as_str())
                || config.get_bool("configsvr").unwrap_or(false) != node.config_server
            {
                return Err(invalid_state());
            }
            let previous = previous.ok_or_else(invalid_state)?;
            node.restore_defaults(tx)?;
            node.query_settings.restore(tx)?;
            tx.restore_sampling(&node.sampler)?;
            node.read_limit
                .publish(crate::cluster_parameters::read_limit(tx)?);
            node.user_writes_blocked
                .store(tx.user_write_block()?.is_some(), Ordering::Release);
            let term = config
                .get_i32("term")
                .ok()
                .and_then(|v| v.checked_add(1))
                .ok_or_else(invalid_state)?;
            config.insert("term", term);
            let at = tx.advance_replica_time()?;
            let primary = Member::new(&node, config, at, previous)?;
            node.check_host(&primary.host, primary.version, primary.term)?;
            if node.config_server {
                tx.verify_router(&format!("{}/{}", node.name, primary.host))?;
                tx.init_history_catalog()?;
                tx.publish_shard_config(primary.version)?;
                node.replacements.restore(tx)?;
            }
            tx.start_oplog(at, i64::from(primary.term), false, &node.oplog)?;
            tx.delete("local", COLLECTION, &Bson::String(node.name.clone()))?;
            tx.insert("local", COLLECTION, &primary.config)?;
            Ok(Some(primary))
        })?;
        if let Some(primary) = saved {
            node.log_term
                .store(i64::from(primary.term), Ordering::Release);
            node.committed(primary.election);
            let mut state = node.lock()?;
            state.member = Some(Arc::new(primary));
            state.counter = 1;
        }
        Ok(node)
    }

    fn lock(&self) -> Result<MutexGuard<'_, Topology>> {
        self.topology
            .lock()
            .map_err(|_| Error::new(1, "InternalError", "replica set state is poisoned"))
    }

    pub(crate) fn initialized(&self) -> bool {
        self.applied.load(Ordering::Acquire) != 0
    }

    pub(crate) fn single_voter(&self) -> bool {
        self.peers.is_none() && !self.config_server
    }

    pub(crate) fn check_user_write(&self) -> Result<()> {
        if self.user_writes_blocked.load(Ordering::Acquire)
            && !crate::authorization::access::has_cluster_grant("bypassWriteBlockingMode")
        {
            return Err(Error::new(371, "UserWritesBlocked", "User writes blocked"));
        }
        Ok(())
    }
    // The commit path already holds the store gate. Never take the topology
    // lock there, as reconfiguration publishes the catalog under that lock.
    pub(crate) fn log_term(&self) -> i64 {
        self.signed_term().abs()
    }
    fn signed_term(&self) -> i64 {
        self.log_term.load(Ordering::Acquire)
    }
    pub(crate) fn term(&self) -> Result<i64> {
        Ok(i64::from(
            self.lock()?.member.as_ref().ok_or_else(uninitialized)?.term,
        ))
    }
    pub(crate) fn committed(&self, at: Timestamp) {
        let packed = (u64::from(at.time) << 32) | u64::from(at.increment);
        if self.applied.fetch_max(packed, Ordering::AcqRel) < packed {
            self.readers.wake();
        }
    }
    pub(crate) fn check_time(&self, field: &str, requested: Timestamp) -> Result<()> {
        let current = self.last();
        if requested > current {
            return Err(Error::new(72,"InvalidOptions",format!("readConcern {field} value must not be greater than the current clusterTime. Requested clusterTime: {{ ts: Timestamp({}, {}) }}; current clusterTime: {{ ts: Timestamp({}, {}) }}",requested.time,requested.increment,current.time,current.increment)));
        }
        Ok(())
    }

    pub(crate) fn last(&self) -> Timestamp {
        let ts = self.applied.load(Ordering::Acquire);
        Timestamp {
            time: (ts >> 32) as u32,
            increment: ts as u32,
        }
    }
    fn configure(
        &self,
        store: &Store,
        worker: &mut Worker,
        command: &Document,
        initiate: bool,
    ) -> Result<Document> {
        let mut state = self.lock()?;
        if initiate && state.member.is_some() {
            return Err(Error::new(23, "AlreadyInitialized", "already initialized"));
        }
        if !initiate && state.member.is_none() {
            return Err(uninitialized());
        }
        if !initiate && !state.role.writable() {
            return Err(Error::new(10107,"NotWritablePrimary",format!("New config is rejected :: caused by :: replSetReconfig should only be run on a writable PRIMARY. Current state {};",state.role.name())));
        }
        let mut reply = doc! {"ok":1.0};
        let default;
        let spec = match command
            .values()
            .next()
            .and_then(Bson::as_document)
            .filter(|d| !d.is_empty())
        {
            Some(spec) => spec,
            None if initiate => {
                reply.insert(
                    "info2",
                    "no configuration specified. Using a default configuration for the set",
                );
                reply.insert("me", self.address.to_string());
                default = self.default_config();
                &default
            }
            None => {
                return Err(Error::new(
                    14,
                    "TypeMismatch",
                    "replSetReconfig requires a configuration object",
                ))
            }
        };
        let previous = state.member.as_deref();
        if command.get_bool("force") == Ok(true) {
            return Err(Error::unsupported(
                "forced replica set reconfiguration is not implemented",
            ));
        }
        let mut config = self.parse_config(spec, previous)?;
        if let Some(group) = store.group() {
            let term = group.term();
            if term == 0 {
                return Err(Error::new(
                    10107,
                    "NotWritablePrimary",
                    "initialize the set on its elected Mako Raft leader",
                ));
            }
            config.insert("term", i32::try_from(term).map_err(|_| invalid_state())?);
        }
        if let Some(old) = previous {
            let version = config.get_i32("version").map_err(|_| invalid_state())?;
            if version <= old.version {
                return Err(Error::new(
                    103,
                    "NewReplicaSetConfigurationIncompatible",
                    format!("New replica set configuration version and term must be greater than old, but {{version: {version}, term: {}}} is not greater than {{version: {}, term: {}}} for replica set {}",old.term,old.version,old.term,self.name),
                ));
            }
        }
        let primary = store.transaction(worker, |tx| {
            tx.internal_write(|tx| {
                let (election, prior) = if let Some(old) = previous {
                    tx.delete("local", COLLECTION, &Bson::String(self.name.clone()))?;
                    (old.election, old.previous)
                } else {
                    let at = tx.advance_replica_time()?;
                    (at, at)
                };
                let mut primary = Member::new(self, config, election, prior)?;
                if let Some(old) = previous {
                    if self.config_server && primary.host != old.host {
                        return Err(Error::unsupported(
                            "changing the config server address requires a routing catalog update",
                        ));
                    }
                    if self.config_server {
                        tx.publish_shard_config(primary.version)?;
                    }
                    primary.election_reason = old.election_reason;
                }
                if initiate {
                    tx.start_oplog(election, i64::from(primary.term), true, &self.oplog)?;
                    if self.config_server {
                        tx.init_router(&format!("{}/{}", self.name, primary.host))?;
                    }
                    if self.peers.is_some() {
                        tx.record_election(election, prior)?;
                    }
                }
                tx.insert("local", COLLECTION, &primary.config)?;
                Ok(primary)
            })
        })?;
        self.log_term
            .store(i64::from(primary.term), Ordering::Release);
        self.committed(primary.election);
        state.member = Some(Arc::new(primary));
        state.role = Role::Primary;
        state.counter += 1;
        self.changed.notify_all();
        Ok(reply)
    }

    pub(crate) fn config_address(&self) -> Result<(String, String)> {
        let state = self.lock()?;
        let host = &state.member.as_ref().ok_or_else(uninitialized)?.host;
        Ok((format!("{}/{}", self.name, host), host.clone()))
    }

    pub(crate) fn handles(name: &str) -> bool {
        matches!(
            name,
            "replSetInitiate"
                | "analyzeShardKey"
                | "appendOplogNote"
                | "cleanupOrphaned"
                | "replSetResizeOplog"
                | "replSetReconfig"
                | "replSetGetStatus"
                | "replSetGetConfig"
                | "replSetGetRBID"
                | "replSetStepUp"
                | "replSetAbortPrimaryCatchUp"
                | "replSetStepDown"
                | "replSetFreeze"
                | "replSetMaintenance"
                | "replSetSyncFrom"
                | "getDefaultRWConcern"
                | "setDefaultRWConcern"
                | "setUserWriteBlockMode"
        )
    }

    fn note(&self, store: &Store, worker: &mut Worker, cmd: &Document) -> Result<Document> {
        let wrong = |key: &str, kind: &str, value: &Bson| {
            Error::new(
                14,
                "TypeMismatch",
                format!(
                    "\"{key}\" had the wrong type. Expected {kind}, found {}",
                    crate::command::bson_type_name(value)
                ),
            )
        };
        let value = cmd
            .get("data")
            .ok_or_else(|| Error::new(4, "NoSuchKey", "Missing expected field \"data\""))?;
        let data = value
            .as_document()
            .ok_or_else(|| wrong("data", "object", value))?;
        let max = match cmd.get("maxClusterTime") {
            Some(Bson::Timestamp(at)) => Some(*at),
            Some(other) => return Err(wrong("maxClusterTime", "timestamp", other)),
            None => None,
        };
        store.transaction(worker,|tx|{
            let last=self.last();
            if let Some(at)=max.filter(|t|*t<=last){
                return Err(Error::new(209,"StaleClusterTime",format!("Requested maxClusterTime {{ ts: Timestamp({}, {}) }} is less or equal to the last primary OpTime: {{ ts: Timestamp({}, {}) }}",at.time,at.increment,last.time,last.increment)));
            }
            tx.oplog_note(data);
            Ok(doc!{"ok":1.0})
        })
    }

    pub(crate) fn execute(
        &self,
        store: &Store,
        worker: &mut Worker,
        name: &str,
        cmd: &Document,
    ) -> Result<Document> {
        if matches!(name, "replSetInitiate" | "replSetReconfig") {
            return self.configure(store, worker, cmd, name == "replSetInitiate");
        }
        if name == "getDefaultRWConcern" {
            return Ok(self.get_defaults(cmd));
        }
        if name == "setDefaultRWConcern" {
            return self.set_defaults(store, worker, cmd);
        }
        let (primary, role, leader) = {
            let state = self.lock()?;
            (
                state.member.clone().ok_or_else(uninitialized)?,
                state.role,
                state.group.leader,
            )
        };
        match name {
            "analyzeShardKey" => store.analyze_shard_key(worker, cmd),
            "appendOplogNote" => self.note(store, worker, cmd),
            "setUserWriteBlockMode" => store.set_user_write_block(worker, self, cmd),
            "replSetGetStatus" => self.status(store, &primary, role, leader),
            "replSetGetConfig" => {
                let mut result = doc! {"config":&primary.config};
                let commitment=match cmd.get("commitmentStatus"){
                    None=>false,
                    Some(Bson::Boolean(v))=>*v,
                    Some(other)=>crate::key::numeric_i64(other)?.ok_or_else(||Error::new(14,"TypeMismatch",format!("Expected boolean or number type for field \"commitmentStatus\", found {}",crate::command::bson_type_name(other))))?!=0,
                };
                if commitment {
                    result.insert("commitmentStatus", true);
                }
                result.insert("ok", 1.0);
                Ok(result)
            }
            "replSetGetRBID" => Ok(doc! {"rbid":1,"ok":1.0}),
            "replSetStepUp"
            | "replSetStepDown"
            | "replSetFreeze"
            | "replSetMaintenance"
            | "replSetSyncFrom"
            | "replSetAbortPrimaryCatchUp" => self.transition(store, worker, name, cmd),
            _ => unreachable!(),
        }
    }
}
