//! Opt-in, single voting member. The configuration and term live in the
//! local catalog. The write gate publishes a majority of one after native
//! certification, durable apply and replication timestamp persistence.
use crate::{
    error::{Error, Result},
    storage::{Store, Worker},
};
use bson::{doc, oid::ObjectId, Bson, DateTime, Document, Timestamp};
use std::{
    net::SocketAddr,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Condvar, Mutex, MutexGuard,
    },
    time::{Duration, Instant},
};
mod concern;
mod config;
mod defaults;
mod discovery;
pub(crate) mod metrics;
pub(crate) mod oplog;
pub(crate) mod participant;
#[cfg(test)]
mod tests;

thread_local! {
    static MEMBER: std::cell::Cell<bool> = const {std::cell::Cell::new(false)};
}

// The generic field validators are also used by the protocol-only endpoint.
// Keep deployment-specific validation scoped to this synchronous invocation.
pub(crate) fn active() -> bool {
    MEMBER.get()
}
pub(crate) struct Scope(bool);
impl Scope {
    pub(crate) fn enter() -> Self {
        Self(MEMBER.replace(true))
    }
}
impl Drop for Scope {
    fn drop(&mut self) {
        MEMBER.set(self.0);
    }
}

const COLLECTION: &str = "system.replset";
pub(crate) const OPLOG: &str = "oplog.rs";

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
    address: SocketAddr,
    process: ObjectId,
    started: Instant,
    topology: Mutex<Topology>,
    changed: Condvar,
    applied: AtomicU64,
    log_term: std::sync::atomic::AtomicI64,
    pub(crate) oplog: oplog::State,
    pub(crate) participants: participant::Registry,
    pub(crate) history: crate::storage::history::History,
    pub(crate) metrics: metrics::Metrics,
    defaults: Mutex<defaults::Defaults>,
    pub(crate) limits: Arc<crate::parameters::Limits>,
}

#[derive(Default)]
struct Topology {
    counter: i64,
    primary: Option<Arc<Primary>>,
}

struct Primary {
    config: Document,
    set_id: ObjectId,
    term: i32,
    version: i32,
    member: i32,
    host: String,
    priority: f64,
    election: Timestamp,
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

impl Primary {
    fn new(config: Document, election: Timestamp, previous: Timestamp) -> Result<Self> {
        let member = config
            .get_array("members")
            .ok()
            .filter(|m| m.len() == 1)
            .and_then(|a| a[0].as_document())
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
    ) -> Result<Self> {
        let node = Self {
            name,
            address,
            process: ObjectId::new(),
            started: Instant::now(),
            topology: Mutex::default(),
            changed: Condvar::new(),
            applied: AtomicU64::new(0),
            log_term: std::sync::atomic::AtomicI64::new(0),
            oplog: oplog::State::new(store, oplog),
            participants: participant::Registry::default(),
            history: crate::storage::history::History::default(),
            metrics: metrics::Metrics::default(),
            defaults: Mutex::default(),
            limits,
        };
        let mut worker = store.attach_worker()?;
        let saved = store.transaction(&mut worker, |tx| {
            let mut configs = tx.scan("local", COLLECTION, None, 2)?;
            let previous = tx.restore_replica_time()?;
            let Some((_, mut config)) = configs.pop() else {
                if previous.is_some() {
                    return Err(invalid_state());
                }
                return Ok(None);
            };
            if !configs.is_empty() || config.get_str("_id") != Ok(node.name.as_str()) {
                return Err(invalid_state());
            }
            let previous = previous.ok_or_else(invalid_state)?;
            node.restore_defaults(tx)?;
            let term = config
                .get_i32("term")
                .ok()
                .and_then(|v| v.checked_add(1))
                .ok_or_else(invalid_state)?;
            config.insert("term", term);
            let at = tx.advance_replica_time()?;
            let primary = Primary::new(config, at, previous)?;
            node.check_host(&primary.host, primary.version, primary.term)?;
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
            state.primary = Some(Arc::new(primary));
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
    // The commit path already holds the store gate. Never take the topology
    // lock there, as reconfiguration publishes the catalog under that lock.
    pub(crate) fn log_term(&self) -> i64 {
        self.log_term.load(Ordering::Acquire)
    }
    pub(crate) fn term(&self) -> Result<i64> {
        Ok(i64::from(
            self.lock()?
                .primary
                .as_ref()
                .ok_or_else(uninitialized)?
                .term,
        ))
    }
    pub(crate) fn committed(&self, at: Timestamp) {
        self.applied.fetch_max(
            (u64::from(at.time) << 32) | u64::from(at.increment),
            Ordering::AcqRel,
        );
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
        if initiate && state.primary.is_some() {
            return Err(Error::new(23, "AlreadyInitialized", "already initialized"));
        }
        if !initiate && state.primary.is_none() {
            return Err(uninitialized());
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
        let previous = state.primary.as_deref();
        if command.get_bool("force") == Ok(true) {
            return Err(Error::unsupported(
                "forced replica set reconfiguration is not implemented",
            ));
        }
        let config = self.parse_config(spec, previous)?;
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
                let primary = Primary::new(config, election, prior)?;
                if initiate {
                    tx.start_oplog(election, i64::from(primary.term), true, &self.oplog)?;
                }
                tx.insert("local", COLLECTION, &primary.config)?;
                Ok(primary)
            })
        })?;
        self.log_term
            .store(i64::from(primary.term), Ordering::Release);
        self.committed(primary.election);
        state.primary = Some(Arc::new(primary));
        state.counter += 1;
        self.changed.notify_all();
        Ok(reply)
    }

    pub(crate) fn handles(name: &str) -> bool {
        matches!(
            name,
            "replSetInitiate"
                | "appendOplogNote"
                | "replSetResizeOplog"
                | "replSetReconfig"
                | "replSetGetStatus"
                | "replSetGetConfig"
                | "replSetGetRBID"
                | "replSetStepUp"
                | "replSetStepDown"
                | "replSetFreeze"
                | "replSetMaintenance"
                | "replSetSyncFrom"
                | "getDefaultRWConcern"
                | "setDefaultRWConcern"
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
        let primary = self.lock()?.primary.clone().ok_or_else(uninitialized)?;
        match name {
            "appendOplogNote" => self.note(store, worker, cmd),
            "replSetGetStatus" => Ok(self.status(&primary)),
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
            "replSetStepUp" => Ok(doc! {"ok":1.0}),
            "replSetStepDown" => Err(Error::unsupported(
                "stepping down a single primary is not implemented",
            )),
            "replSetFreeze" | "replSetMaintenance" | "replSetSyncFrom" => Err(Error::new(
                95,
                "NotSecondary",
                match name {
                    "replSetFreeze" => {
                        "Cannot freeze node when primary or running for election, state: Primary"
                    }
                    "replSetSyncFrom" => "primaries don't sync",
                    _ => "primaries can't modify maintenance mode",
                },
            )),
            _ => unreachable!(),
        }
    }
}
