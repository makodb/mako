//! Cluster discovery and the standalone manager's process composition.
use crate::{
    migration::{Kind, Schema, TableSpec},
    node::{Config as NodeConfig, ReplicaPeer},
    rpc::Network,
    wire::{Error, ErrorCode, Message, ReplicaSet, Reply, Result},
};
use mako_sharding::{host::ManagerClient, types::Status};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::PathBuf, sync::Arc, time::Duration};
pub mod inspection;
#[cfg(feature = "logging")]
mod log;
#[cfg(feature = "logging")]
mod operations;
pub mod registry;
pub const DISCOVER: u32 = 200;
pub const CHECKPOINT: u32 = 201;

#[derive(Clone, Debug, Serialize, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Connection {
    pub cluster: String,
    pub endpoints: Vec<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    #[serde(default = "one")]
    pub workers: u32,
    pub nodes: u32,
    pub tables: Vec<TableSpec>,
    #[serde(default)]
    pub warehouses_per_shard: u32,
    pub peers: BTreeMap<u32, String>,
    #[serde(default)]
    pub replica_groups: BTreeMap<u32, ReplicaSet>,
    #[serde(default = "yes")]
    pub durable_shards: bool,
}
fn yes() -> bool {
    true
}
fn one() -> u32 {
    1
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub cluster: String,
    pub listen: String,
    pub directory: PathBuf,
    pub create: bool,
    pub manifest: Manifest,
    #[serde(default)]
    pub replication: Option<Replication>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Replication {
    #[serde(default)]
    pub promotion: crate::replication::PromotionLimits,
    pub group: u64,
    pub id: u16,
    pub listen: String,
    pub peers: Vec<ReplicaPeer>,
}
impl Config {
    /// Offline validation; does not bind listeners, install schemas or open storage.
    pub fn validate(&self) -> Result<()> {
        self.clone().normalize()
    }
    fn normalize(&mut self) -> Result<()> {
        self.listen = crate::rpc::listener(&self.listen)?;
        crate::configuration::normalize_directory(
            &mut self.manifest.peers,
            &mut self.manifest.replica_groups,
        )?;
        if self.cluster.is_empty()
            || self.cluster.len() > 256
            || self.cluster.chars().any(char::is_control)
            || self.directory.as_os_str().is_empty()
        {
            return Err(invalid("manager requires a 1..256 byte cluster name without control characters and a directory"));
        }
        if self.manifest.workers == 0 || self.manifest.workers > 64 {
            return Err(invalid("invalid manager worker count"));
        }
        Schema::new(
            self.manifest.tables.clone(),
            self.manifest.nodes,
            self.manifest.warehouses_per_shard,
        )?;
        for owner in 0..self.manifest.nodes {
            if !self.manifest.peers.contains_key(&owner)
                && !self.manifest.replica_groups.contains_key(&owner)
            {
                return Err(invalid("manager topology misses a data shard"));
            }
        }
        registry::Registry::bootstrap(&self.manifest)?;
        if let Some(replica) = &mut self.replication {
            replica.listen = crate::rpc::listener(&replica.listen)?;
            crate::configuration::normalize_voters(&mut replica.peers)?;
            if self.create && replica.peers.len() > 1 && replica.group == 0 {
                return Err(invalid(
                    "initial manager voters need an assigned Raft group ID",
                ));
            }
            if replica.listen == self.listen {
                return Err(invalid("duplicate manager listener"));
            }
            if !replica.peers.iter().any(|p| p.id == replica.id) {
                return Err(invalid(
                    "manager replica missing from its bootstrap peer list",
                ));
            }
        }
        Ok(())
    }
}
fn invalid(message: &str) -> Error {
    Error::new(ErrorCode::Invalid, message)
}
impl Connection {
    pub fn call(&self, network: &Network, operation: u32, payload: &[u8]) -> Result<Vec<u8>> {
        if self.cluster.is_empty() || self.endpoints.is_empty() {
            return Err(invalid("manager cluster and endpoints are required"));
        }
        let mut last = Error::new(ErrorCode::Transport, "manager unavailable");
        for address in &self.endpoints {
            match network.call(
                address,
                Message::Manager {
                    cluster: self.cluster.clone(),
                    operation,
                    payload: payload.to_vec(),
                },
                Duration::from_secs(5),
            ) {
                Ok(Reply::Migration { status, payload }) if status == Status::Ok as u32 => {
                    return Ok(payload)
                }
                Ok(Reply::Migration { status, .. }) if status == Status::Invalid as u32 => {
                    return Err(invalid("manager rejected cluster or control request"))
                }
                Ok(Reply::Migration { status, .. }) => {
                    last = crate::storage::shard_error(mako_sharding::wire::status(status))
                }
                Ok(Reply::Error(e)) if e.code == ErrorCode::Invalid => return Err(e),
                Ok(Reply::Error(e)) => last = e,
                Err(e) => last = e,
                _ => last = invalid("unexpected manager response"),
            }
        }
        Err(last)
    }
    pub fn discover(&self) -> Result<Manifest> {
        crate::wire::decode(&self.call(&Network::default(), DISCOVER, &[])?)
    }
}
pub(crate) struct Client {
    pub connection: Connection,
    pub network: Arc<Network>,
    pub store: std::sync::Weak<crate::storage::Store>,
}
impl ManagerClient for Client {
    fn members(&self) -> std::result::Result<Vec<u32>, Status> {
        let store = self.store.upgrade().ok_or(Status::Retry)?;
        let membership = store.membership.get().ok_or(Status::Retry)?;
        let registry = membership.snapshot();
        // The initial HELLO needs the other founders' journal IDs. The
        // regular snapshot poll begins only after all HELLOs have succeeded.
        if registry.shards.values().any(|shard| {
            registry::core::can_participate(shard.phase)
                && shard.founder_label.is_none()
                && shard
                    .replicas
                    .as_ref()
                    .is_some_and(|r| r.endpoints.len() == 1)
        }) {
            let _ = membership.refresh(&store);
            return Ok(membership.snapshot().members());
        }
        Ok(registry.members())
    }
    fn call(&self, operation: u32, payload: &[u8]) -> std::result::Result<Vec<u8>, Status> {
        if operation == mako_sharding::wire::SNAPSHOT {
            if let Some(store) = self.store.upgrade() {
                if let Some(membership) = store.membership.get() {
                    let _ = membership.refresh(&store);
                }
            }
        }
        self.connection
            .call(&self.network, operation, payload)
            .map_err(crate::migration::status)
    }
}
/// Resolve authoritative configuration before opening any local data directory.
pub fn configure(node: &mut NodeConfig) -> Result<()> {
    node.normalize_addresses()?;
    let Some(connection) = &node.manager else {
        return Ok(());
    };
    let manifest = connection.discover()?;
    let registry = connection.registry()?;
    registry.validate(manifest.workers)?;
    if !registry.shards.contains_key(&node.owner) || node.volatile == manifest.durable_shards {
        return Err(invalid("shard identity/durability differs from manager"));
    }
    let shard = &registry.shards[&node.owner];
    let advertised = node
        .replication
        .as_ref()
        .map_or(node.listen.as_str(), |r| {
            r.transaction_endpoint(&node.listen)
        })
        .to_owned();
    let valid_endpoint = shard.replicas.as_ref().map_or_else(
        || shard.endpoint == advertised,
        // A mapped listener may differ, but cannot be another member's
        // registered endpoint. Otherwise a copied voter list could let a
        // learner start under the ID of its founder.
        |group| {
            group.endpoints.contains(&advertised)
                && (node.listen == advertised || !group.endpoints.contains(&node.listen))
        },
    );
    if !valid_endpoint {
        return Err(invalid(
            "shard transaction endpoint is not registered with manager",
        ));
    }
    if manifest.workers == 0 || manifest.workers > 64 {
        return Err(invalid("invalid manager worker count"));
    }
    match (shard.replicas.as_ref(), node.replication.as_mut()) {
        (Some(group), Some(replica))
            if group.group == replica.group || shard.founder_label == Some(replica.group) =>
        {
            replica.group = group.group;
            // The first membership carries both addresses for the group's
            // whole life. Without them no later learner could be promoted.
            if replica.create
                && !replica.peers.iter().all(|p| group.endpoints.contains(&p.endpoint))
            {
                return Err(invalid(
                    "every initial voter needs its registered transaction endpoint",
                ));
            }
        }
        (None, None) => {}
        _ => return Err(invalid("shard replication group differs from manager")),
    }
    // The durable reservation binds a learner's data endpoint to its Raft
    // identity. A copied voter configuration must never bootstrap a second
    // process under the original voter's ID.
    // A removed server's receipt remains replayable, but a later addition
    // may have reused that endpoint. Check only its current reservation.
    let reservation = registry
        .receipts
        .values()
        .filter_map(|receipt| match &receipt.request.action {
            registry::Action::Replica {
                id: owner,
                change: crate::replication::ReplicaChange::AddLearner { id, raft, endpoint },
                ..
            } if *owner == node.owner && *endpoint == advertised => {
                Some((receipt.version, *id, raft))
            }
            _ => None,
        })
        .max_by_key(|(version, _, _)| *version);
    if let Some((_, id, raft)) = reservation {
        let replica = node
            .replication
            .as_ref()
            .ok_or_else(|| invalid("learner requires replication"))?;
        if replica.id != id
            || replica.advertised_raft() != *raft
            || (replica.create && replica.peers.iter().any(|peer| peer.id == id))
        {
            return Err(invalid(
                "learner configuration differs from reserved identity/bootstrap",
            ));
        }
    }
    node.workers = manifest.workers;
    node.nodes = manifest.nodes;
    node.tables = manifest.tables;
    node.warehouses_per_shard = manifest.warehouses_per_shard;
    node.peers = registry.endpoints();
    node.replica_groups = registry.replicas();
    node.migration = true;
    Ok(())
}
#[cfg(feature = "logging")]
struct Host {
    cluster: String,
    log: Arc<log::Log>,
    network: Arc<Network>,
    manifest: Manifest,
    retirement_cursor: std::sync::atomic::AtomicUsize,
}
#[cfg(feature = "logging")]
impl mako_sharding::manager::Host for Host {
    fn members(&self) -> std::result::Result<Vec<u32>, Status> {
        Ok(self
            .log
            .registry()
            .map_err(crate::migration::status)?
            .members())
    }
    fn can_migrate(&self, source: u32, destination: u32) -> std::result::Result<bool, Status> {
        let registry = self.log.registry().map_err(crate::migration::status)?;
        Ok(registry::core::can_migrate(
            registry.phase(source),
            registry.phase(destination),
        ))
    }
    fn tick(&self) {
        let _ = self.reconcile_registry();
    }
    fn authority(&self) -> std::result::Result<u64, Status> {
        self.log.authority()
    }
    fn metadata(
        &self,
        term: u64,
    ) -> std::result::Result<Box<dyn mako_sharding::runtime_durability::MetadataKv>, Status> {
        self.log.metadata(term)
    }
    fn peer(
        &self,
        owner: u32,
        operation: u32,
        payload: &[u8],
    ) -> std::result::Result<Vec<u8>, Status> {
        let registry = self.log.registry().map_err(crate::migration::status)?;
        let shard = registry.shards.get(&owner).ok_or(Status::Invalid)?;
        let address = if let Some(group) = &shard.replicas {
            self.network
                .find_leader(owner, group, Duration::from_secs(3))
                .map_err(crate::migration::status)?
        } else {
            shard.endpoint.clone()
        };
        match self
            .network
            .call(
                &address,
                Message::Migration {
                    owner,
                    operation,
                    payload: payload.to_vec(),
                },
                crate::migration::rpc_timeout(operation),
            )
            .map_err(crate::migration::status)?
        {
            Reply::Migration { status, payload } => {
                mako_sharding::wire::checked(mako_sharding::wire::status(status))?;
                Ok(payload)
            }
            Reply::Error(e) => Err(crate::migration::status(e)),
            _ => Err(Status::Invalid),
        }
    }
}
#[cfg(feature = "logging")]
pub struct RunningManager {
    server: Option<crate::rpc::RpcServer>,
    manager: Arc<mako_sharding::manager::Manager>,
    log: Arc<log::Log>,
    worker: Option<std::thread::JoinHandle<()>>,
    observer: Option<std::thread::JoinHandle<()>>,
    operations: Arc<operations::Operations>,
}
#[cfg(feature = "logging")]
impl RunningManager {
    pub fn start(mut config: Config) -> Result<Self> {
        config.normalize()?;
        let schema = Schema::new(
            config.manifest.tables.clone(),
            config.manifest.nodes,
            config.manifest.warehouses_per_shard,
        )?;
        schema.install()?;
        let runtime = mako_sharding::runtime::runtime();
        let mut hello = runtime
            .deployment_identity(config.manifest.nodes, true, config.manifest.durable_shards)
            .map_err(crate::storage::shard_error)?;
        hello.extend_from_slice(&7u32.to_le_bytes());
        hello.push(u8::from(config.manifest.durable_shards));
        let log = log::Log::start(&config)?;
        let network = Arc::new(Network::default());
        let host = Arc::new(Host {
            cluster: config.cluster.clone(),
            log: log.clone(),
            network: network.clone(),
            manifest: config.manifest.clone(),
            retirement_cursor: std::sync::atomic::AtomicUsize::new(0),
        });
        let identity =
            crate::wire::encode(&(b"MAKO-MANAGER-2", &config.cluster, &config.manifest))?;
        let manager = mako_sharding::manager::Manager::start(
            registry::core::ID_LIMIT,
            config
                .manifest
                .tables
                .iter()
                .map(|t| (t.name.as_bytes().to_vec(), t.id, t.kind == Kind::Governed))
                .collect(),
            runtime
                .initial_tables(config.manifest.nodes)
                .map_err(crate::storage::shard_error)?,
            identity,
            hello,
            host.clone(),
        )
        .map_err(crate::storage::shard_error)?;
        let (send, receive) =
            std::sync::mpsc::sync_channel::<(Message, crate::rpc::Respond)>(operations::CAPACITY);
        let operations = Arc::new(operations::Operations::default());
        let operation_state = operations.clone();
        let cluster_name = config.cluster.clone();
        let started = std::time::Instant::now();
        let config = Arc::new(config);
        let observed = config.clone();
        let actor = manager.clone();
        let journal = log.clone();
        let listen = config.listen.clone();
        let worker = std::thread::Builder::new()
            .name("manager-rpc".into())
            .spawn(move || {
                use std::sync::atomic::Ordering;
                let _worker = operations::Worker(&operation_state);
                while let Ok((message, respond)) = receive.recv() {
                    operation_state.queued.fetch_sub(1, Ordering::Relaxed);
                    // This check admits at most the one in-flight request. Stop
                    // rejects all later queued operations without executing them.
                    if !operation_state.accepting() {
                        operation_state.rejected.fetch_add(1, Ordering::Relaxed);
                        respond(Reply::Error(Error::new(
                            ErrorCode::Closed,
                            "manager shutting down; retry the same request after restart",
                        )));
                        continue;
                    }
                    operation_state.active.store(1, Ordering::Release);
                    let mut detail = None;
                    let result = (|| {
                        let Message::Manager {
                            cluster,
                            operation,
                            payload,
                        } = message
                        else {
                            return Err(Status::Invalid);
                        };
                        if cluster != config.cluster {
                            return Err(Status::Invalid);
                        }
                        #[cfg(feature = "test-hooks")]
                        if operation == 202 {
                            let isolated: bool =
                                crate::wire::decode(&payload).map_err(|_| Status::Invalid)?;
                            journal.isolate(isolated);
                            return Ok(Vec::new());
                        }
                        if !actor.ready() {
                            return Err(Status::Retry);
                        }
                        match operation {
                            inspection::MIGRATIONS => {
                                let request: inspection::Page =
                                    crate::wire::decode(&payload).map_err(|_| Status::Invalid)?;
                                let (records, more) = actor
                                    .inspect_migrations(request.after, request.limit as usize)?;
                                let page = inspection::MigrationPage::from_records(records, more)?;
                                crate::wire::encode(&page).map_err(|_| Status::Invalid)
                            }
                            DISCOVER if payload.is_empty() => {
                                crate::wire::encode(&config.manifest).map_err(|_| Status::Invalid)
                            }
                            registry::REGISTRY if payload.is_empty() => crate::wire::encode(
                                &journal.registry().map_err(crate::migration::status)?,
                            )
                            .map_err(|_| Status::Invalid),
                            registry::BIND_FOUNDER => {
                                let (owner, endpoint, label, group): (u32, String, u64, u64) =
                                    crate::wire::decode(&payload).map_err(|_| Status::Invalid)?;
                                host.bind_founder(owner, &endpoint, label, group)
                                    .map_err(crate::migration::status)?;
                                Ok(Vec::new())
                            }
                            registry::REPLICATION => {
                                let owner =
                                    crate::wire::decode(&payload).map_err(|_| Status::Invalid)?;
                                let registry =
                                    journal.registry().map_err(crate::migration::status)?;
                                let report = crate::replication::call(
                                    &host.network,
                                    &host.cluster,
                                    &registry,
                                    owner,
                                    None,
                                )
                                .map_err(crate::migration::status)?;
                                crate::wire::encode(&report).map_err(|_| Status::Invalid)
                            }
                            registry::CHANGE => {
                                let request =
                                    crate::wire::decode(&payload).map_err(|_| Status::Invalid)?;
                                let receipt =
                                    host.registry_change(&actor, request).map_err(|error| {
                                        let status = crate::migration::status(error.clone());
                                        detail = Some(error);
                                        status
                                    })?;
                                crate::wire::encode(&receipt).map_err(|_| Status::Invalid)
                            }
                            CHECKPOINT if payload.is_empty() => journal
                                .checkpoint()
                                .map(|_| Vec::new())
                                .map_err(|_| Status::Io),
                            _ => actor.handle(operation, payload),
                        }
                    })();
                    operation_state.active.store(0, Ordering::Release);
                    operation_state.completed.fetch_add(1, Ordering::Relaxed);
                    if result.is_err() {
                        operation_state.failed.fetch_add(1, Ordering::Relaxed);
                    }
                    respond(match result {
                        Ok(payload) => Reply::Migration { status: 0, payload },
                        Err(_) if detail.is_some() => Reply::Error(detail.expect("saved error")),
                        Err(status) => Reply::Migration {
                            status: status as u32,
                            payload: Vec::new(),
                        },
                    });
                }
            })
            .map_err(|e| {
                log.shutdown();
                manager.shutdown();
                Error::new(ErrorCode::Fatal, e.to_string())
            })?;
        // Status needs a fresh readiness barrier, but must not queue behind
        // registry work, checkpoint syncs or other blocked control requests.
        // Never run the barrier on SRPC's reactor.
        let (inspect, queries) = std::sync::mpsc::sync_channel::<crate::rpc::Respond>(1);
        let actor = manager.clone();
        let journal = log.clone();
        let observer = std::thread::Builder::new()
            .name("manager-status".into())
            .spawn(move || {
                while let Ok(respond) = queries.recv() {
                    let status = journal.inspect(&observed, started, actor.ready());
                    respond(match crate::wire::encode(&status) {
                        Ok(payload) => Reply::Migration { status: 0, payload },
                        Err(error) => Reply::Error(error),
                    });
                }
            });
        let observer = match observer {
            Ok(observer) => observer,
            Err(error) => {
                drop(send);
                let _ = worker.join();
                log.shutdown();
                manager.shutdown();
                return Err(Error::new(ErrorCode::Fatal, error.to_string()));
            }
        };
        let incoming = operations.clone();
        let server = match crate::rpc::RpcServer::start(
            &network,
            &listen,
            move |message, respond| {
                use std::sync::atomic::Ordering;
                // Cheap local metrics remain available even when the serialized
                // control worker is busy. This path performs no storage I/O.
                if matches!(&message, Message::Manager { cluster, operation: inspection::METRICS, payload }
                    if cluster == &cluster_name && payload.is_empty())
                {
                    match crate::wire::encode(&incoming.snapshot(&cluster_name)) {
                        Ok(payload) => respond(Reply::Migration { status: 0, payload }),
                        Err(error) => respond(Reply::Error(error)),
                    }
                    return;
                }
                if !incoming.accepting() {
                    incoming.rejected.fetch_add(1, Ordering::Relaxed);
                    respond(Reply::Error(Error::new(
                        ErrorCode::Closed,
                        "manager shutting down",
                    )));
                    return;
                }
                if matches!(&message, Message::Manager { cluster, operation: inspection::STATUS, payload }
                    if cluster == &cluster_name && payload.is_empty())
                {
                    if let Err(
                        std::sync::mpsc::TrySendError::Full(respond)
                        | std::sync::mpsc::TrySendError::Disconnected(respond),
                    ) = inspect.try_send(respond)
                    {
                        respond(Reply::Error(Error::new(
                            ErrorCode::Busy,
                            "manager status queue full",
                        )));
                    }
                    return;
                }
                incoming.queued.fetch_add(1, Ordering::Relaxed);
                if let Err(error) = send.try_send((message, respond)) {
                    incoming.queued.fetch_sub(1, Ordering::Relaxed);
                    incoming.rejected.fetch_add(1, Ordering::Relaxed);
                    let (_, respond) = match error {
                        std::sync::mpsc::TrySendError::Full(work)
                        | std::sync::mpsc::TrySendError::Disconnected(work) => work,
                    };
                    respond(Reply::Error(Error::new(
                        ErrorCode::Busy,
                        "manager queue full",
                    )));
                } else {
                    incoming.accepted.fetch_add(1, Ordering::Relaxed);
                }
            },
        ) {
            Ok(server) => server,
            Err(error) => {
                log.shutdown();
                manager.shutdown();
                let _ = worker.join();
                let _ = observer.join();
                return Err(error);
            }
        };
        Ok(Self {
            server: Some(server),
            manager,
            log,
            worker: Some(worker),
            observer: Some(observer),
            operations,
        })
    }
    pub fn address(&self) -> &str {
        self.server.as_ref().expect("manager running").address()
    }
    pub fn set_promotion_limits(&self, limits: crate::replication::PromotionLimits) -> Result<()> {
        self.log.set_promotion_limits(limits)
    }
    pub fn ready(&self) -> bool {
        self.manager.ready()
    }
    pub fn failure(&self) -> Option<String> {
        if !self
            .operations
            .worker_alive
            .load(std::sync::atomic::Ordering::Acquire)
        {
            return Some("manager control worker stopped unexpectedly".into());
        }
        if self
            .observer
            .as_ref()
            .is_some_and(|observer| observer.is_finished())
        {
            return Some("manager status worker stopped unexpectedly".into());
        }
        if self.manager.worker_finished() {
            return Some("manager migration driver stopped unexpectedly".into());
        }
        self.log.failure()
    }
    pub fn shutdown(&mut self) {
        self.operations.stop();
        self.server.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        // Drain the admitted control request first. The status worker and
        // migration driver may be waiting for a fresh quorum on this host.
        self.log.shutdown();
        if let Some(observer) = self.observer.take() {
            let _ = observer.join();
        }
        self.manager.shutdown();
    }
}
#[cfg(feature = "logging")]
impl Drop for RunningManager {
    fn drop(&mut self) {
        self.shutdown();
    }
}
