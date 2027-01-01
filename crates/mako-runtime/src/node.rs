//! Production process ownership for the native shard runtime. Configuration is
//! validated before workers or listeners start; stop joins all affine workers.
#[cfg(all(feature = "logging", feature = "rocksdb-engine"))]
pub mod group;
use crate::{
    gateway,
    migration::{RunningMigration, Schema, TableSpec},
    receiver::RunningShard,
    rpc::Network,
    storage::{engine, CommitLog, MemoryLog, Store},
    wire::*,
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::PathBuf, sync::Arc};

/// The generation controller beside a public native RocksDB data path.
#[cfg(any(feature = "logging", feature = "rocksdb-engine"))]
pub fn native_data_control_path(path: &std::path::Path) -> PathBuf {
    sto_rocksdb::control_path(path)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReplicaPeer {
    pub id: u16,
    pub address: String,
    /// Transaction service address for this voter.
    #[serde(default)]
    pub endpoint: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReplicaConfig {
    #[serde(default)]
    pub promotion: crate::replication::PromotionLimits,
    pub group: u64,
    pub id: u16,
    pub listen: String,
    /// Raft address that other members use for a server that joined later and
    /// so is not in `peers`. Without it the saved address stays in force.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    pub peers: Vec<ReplicaPeer>,
    pub directory: PathBuf,
    #[serde(default)]
    pub create: bool,
    #[serde(default = "durable")]
    pub sync_writes: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PersistenceConfig {
    pub directory: PathBuf,
    #[serde(default)]
    pub create: bool,
    #[serde(default = "durable")]
    pub sync_writes: bool,
}
fn durable() -> bool {
    true
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InitialRow {
    pub table: u64,
    #[serde(default)]
    pub warehouse: u32,
    pub key: Vec<u8>,
    pub value: Vec<u8>,
}
fn one() -> u32 {
    1
}
fn capacity() -> usize {
    64
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum EngineConfig {
    #[default]
    Masstree,
    #[serde(rename = "rocksdb")]
    RocksDb {
        directory: PathBuf,
        /// Keep the committed working image in Masstree and batch rows to RocksDB.
        #[serde(default)]
        masstree: bool,
        #[serde(default)]
        history: HistoryOptions,
    },
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default)]
    pub manager: Option<crate::manager::Connection>,
    #[serde(default)]
    pub engine: EngineConfig,
    pub owner: u32,
    pub nodes: u32,
    pub listen: String,
    pub tables: Vec<TableSpec>,
    #[serde(default = "one")]
    pub workers: u32,
    #[serde(default = "one")]
    pub gateway_workers: u32,
    #[serde(default = "capacity")]
    pub queue_capacity: usize,
    #[serde(default)]
    pub warehouses_per_shard: u32,
    #[serde(default)]
    pub peers: BTreeMap<u32, String>,
    #[serde(default)]
    pub migration: bool,
    #[serde(default)]
    pub initial: Vec<InitialRow>,
    #[serde(default)]
    pub replication: Option<ReplicaConfig>,
    #[serde(default)]
    pub persistence: Option<PersistenceConfig>,
    /// Explicit development/test mode. Production requires a local or Raft log.
    #[serde(default)]
    pub volatile: bool,
    #[serde(default)]
    pub replica_groups: BTreeMap<u32, ReplicaSet>,
}
impl Config {
    #[cfg(any(feature = "logging", feature = "rocksdb-engine"))]
    pub(crate) fn storage_identity(&self) -> Result<Vec<u8>> {
        let mut specs = self.tables.clone();
        specs.sort_by_key(|spec| spec.id);
        let mut identity =
            crate::wire::encode(&(self.owner, self.nodes, self.warehouses_per_shard, specs))?;
        // Migration control rows are a versioned, reserved part of this
        // schema. A fixed-placement directory cannot silently acquire it.
        if self.migration {
            identity.extend_from_slice(b"MAKO-MIGRATION-CONTROL-03");
            identity.extend_from_slice(&crate::wire::encode(&self.manager.as_ref().map(|m|&m.cluster))?);
        }
        Ok(identity)
    }
    #[cfg(any(feature = "logging", feature = "rocksdb-engine"))]
    pub(crate) fn native_tables(&self) -> Result<Vec<sto_rocksdb::Table>> {
        let schema = self.schema()?;
        // Warehouse workloads use their existing physical log IDs. Native
        // directory adoption is the raw column-family API, not a TPC-C loader.
        if self.tables.iter().any(|t| t.warehouse) { return Ok(Vec::new()); }
        let mut tables = self.tables.iter().map(|t| Ok(sto_rocksdb::Table {
            id: u64::from(schema.log_id(TableKey { table: t.id, warehouse: 0 })?),
            name: t.name.clone(),
        })).collect::<Result<Vec<_>>>()?;
        tables.sort_by_key(|t| t.id);
        Ok(tables)
    }
    #[cfg(feature = "logging")]
    pub(crate) fn log_mode(&self) -> Result<crate::log::Mode> {
        match (&self.persistence, &self.replication) {
            (Some(c), None) => Ok(crate::log::Mode::Local(raft_host::LocalConfig {
                initial_state: [0; 32],
                group: u64::from(self.owner),
                directory: c.directory.join("log"),
                create: c.create,
                sync_writes: c.sync_writes,
            })),
            (None, Some(c)) => Ok(crate::log::Mode::Raft(raft_host::Config {
                promotion: c.promotion.into(),
                group: c.group,
                // A founding voter allocates its group ID. A reopen checks its
                // shard number, whether or not addresses are configured yet.
                namespace: (c.group == 0 && self.manager.is_none())
                    .then_some(u64::from(self.owner)),
                node: c.id,
                listen: c.listen.clone(),
                address: c.address.clone().unwrap_or_default(),
                endpoint: c.transaction_endpoint(&self.listen).to_owned(),
                peers: c
                    .peers
                    .iter()
                    .map(|peer| raft_host::Peer {
                        id: peer.id,
                        address: peer.address.clone(),
                        endpoint: peer.endpoint.clone(),
                    })
                    .collect(),
                directory: c.directory.join("log"),
                create: c.create,
                sync_writes: c.sync_writes,
                ..raft_host::Config::default()
            })),
            _ => Err(Error::new(ErrorCode::Invalid, "expected one durable log")),
        }
    }

    pub fn schema(&self) -> Result<Arc<Schema>> {
        self.validate_addresses()?;
        if let EngineConfig::RocksDb { history, .. } = &self.engine {
            history
                .validate(self.nodes > 1 || self.migration)
                .map_err(|e| Error::new(ErrorCode::Invalid, e))?;
            if *history != HistoryOptions::default() && self.volatile {
                return Err(Error::new(
                    ErrorCode::Invalid,
                    "history settings require a logged RocksDB image",
                ));
            }
        }
        if self.migration && self.manager.is_none() {
            return Err(Error::new(
                ErrorCode::Invalid,
                "migration requires a separate manager",
            ));
        }
        if let EngineConfig::RocksDb { directory, .. } = &self.engine {
            if directory.as_os_str().is_empty() {
                return Err(Error::new(
                    ErrorCode::Invalid,
                    "RocksDB data directory must not be empty",
                ));
            }
        }

        if self
            .persistence
            .as_ref()
            .is_some_and(|cfg| cfg.directory.as_os_str().is_empty())
            || self
                .replication
                .as_ref()
                .is_some_and(|cfg| cfg.directory.as_os_str().is_empty())
        {
            return Err(Error::new(
                ErrorCode::Invalid,
                "log directory must not be empty",
            ));
        }
        let persistent = self.persistence.is_some() || self.replication.is_some();
        if self.replication.as_ref().is_some_and(|r| {
            r.create && r.group == 0 && (r.peers.len() != 1 || r.peers[0].id != r.id)
        }) {
            return Err(Error::new(
                ErrorCode::Invalid,
                "a learner or initial quorum needs an assigned Raft group ID",
            ));
        }
        if !persistent && matches!(self.engine, EngineConfig::RocksDb { masstree: true, .. }) {
            return Err(Error::new(
                ErrorCode::Invalid,
                "Masstree over RocksDB requires a durable transaction log",
            ));
        }
        if persistent == self.volatile {
            return Err(Error::new(ErrorCode::Invalid,
                "configure a local persistence directory or Raft; volatile=true is an exclusive development/test mode"));
        }

        if self.replica_groups.iter().any(|(owner, group)| {
            *owner >= if self.manager.is_some() {mako_sharding::registry::ID_LIMIT} else {self.nodes}
                || group.endpoints.is_empty()
                || group.endpoints.iter().any(String::is_empty)
        }) {
            return Err(Error::new(
                ErrorCode::Invalid,
                "invalid shard replica group",
            ));
        }
        if self.persistence.is_some() && self.replication.is_some() {
            return Err(Error::new(
                ErrorCode::Invalid,
                "configure local persistence or Raft, not both",
            ));
        }
        if self.migration
            && (self.persistence.as_ref().is_some_and(|c| !c.sync_writes)
                || self.replication.as_ref().is_some_and(|c| !c.sync_writes))
        {
            return Err(Error::new(
                ErrorCode::Invalid,
                "persistent migration requires synchronous log durability",
            ));
        }
        if (self.replication.is_some() || self.persistence.is_some()) && !self.initial.is_empty() {
            return Err(Error::new(
                ErrorCode::Invalid,
                "load replicated rows through transactions after leader readiness",
            ));
        }
        if self.owner >= if self.manager.is_some() {mako_sharding::registry::ID_LIMIT} else {self.nodes}
            || self.workers == 0
            || self.gateway_workers == 0
            || self.gateway_workers > 64
            || self.queue_capacity == 0
            || self.listen.is_empty()
        {
            return Err(Error::new(
                ErrorCode::Invalid,
                "invalid shard configuration",
            ));
        }
        if self
            .nodes
            .checked_mul(self.workers)
            .is_none_or(|lanes| lanes > 256)
        {
            return Err(Error::new(
                ErrorCode::Capacity,
                "too many participant lanes",
            ));
        }
        if self.peers.keys().any(|owner| *owner >= if self.manager.is_some() {mako_sharding::registry::ID_LIMIT} else {self.nodes}) {
            return Err(Error::new(
                ErrorCode::Invalid,
                "peer outside shard topology",
            ));
        }
        if self.migration && self.manager.is_none()
            && (0..self.nodes).any(|owner| owner != self.owner && !self.peers.contains_key(&owner))
        {
            return Err(Error::new(
                ErrorCode::Invalid,
                "migration requires every peer endpoint",
            ));
        }
        let schema = Schema::new(self.tables.clone(), self.nodes, self.warehouses_per_shard)?;
        for row in &self.initial {
            if row.key.len() > MAX_KEY || row.value.len() > MAX_VALUE {
                return Err(Error::new(
                    ErrorCode::Capacity,
                    "initial row exceeds storage limits",
                ));
            }
            let target = schema.target(
                TableKey {
                    table: row.table,
                    warehouse: row.warehouse,
                },
                &row.key,
                self.owner,
                false,
            )?;
            if target.owner != self.owner {
                return Err(Error::new(
                    ErrorCode::Invalid,
                    "initial row belongs to another shard",
                ));
            }
        }
        Ok(schema)
    }
}

/// Shareable application services. Each calling thread creates its own affine
/// storage worker; the process still owns shutdown through RunningNode.
#[derive(Clone)]
pub struct Handle {
    pub store: Arc<Store>,
    pub schema: Arc<Schema>,
    pub network: Arc<Network>,
}
#[cfg(feature = "logging")]
impl Handle {
    pub fn health(&self) -> Result<()> {
        self.store.health()
    }
    /// Local Raft observation for embedded applications; never a quorum lease.
    pub fn raft_status(&self) -> Option<raft_host::Status> {
        self.store.raft_status()
    }
    /// Fault injection for an embedded fixture with a live Raft group.
    #[cfg(feature = "adoption-test-hooks")]
    pub fn raft_for_test(&self) -> &raft_host::Host {
        self.store.raft.get().expect("replicated fixture")
    }
    /// Term hint for reserving recovered coordinator streams. Like coordinator
    /// admission, wait out the interval between the two journal owners. The
    /// journal read and transaction admission still check authority themselves.
    pub fn coordinator_term(&self) -> Option<u64> {
        let _enter = self.store.coordinators.read();
        let status = self.store.log.replica_status(self.store.owner);
        status.leader.then_some(status.term)
    }
    /// On a live replica the leader orders a setting shared by the group.
    pub fn set_checkpoint_bytes(&self, limit: u64) -> Result<()> {
        if limit == 0 {
            return Err(Error::new(ErrorCode::Invalid, "checkpoint bytes must be positive"));
        }
        if let Some(log) = self.store.local.get() {
            return log.set_checkpoint_bytes(limit);
        }
        self.store.raft.get()
            .ok_or_else(|| Error::new(ErrorCode::Invalid, "checkpoint requires a persistent log"))?
            .set_checkpoint_bytes(limit).map_err(crate::log::ownership::setting_error)
    }
    /// Use only on open, when a replicated journal can still be electing.
    pub fn checkpoint_bytes_on_open(&self, limit: u64) -> Result<()> {
        if let Some(host) = self.store.raft.get() {
            return host.checkpoint_bytes_on_open(limit).map_err(crate::log::ownership::setting_error);
        }
        if let Some(host) = self.store.local.get().and_then(|log| log.local_host()) {
            return host.checkpoint_bytes_on_open(limit).map_err(crate::log::ownership::setting_error);
        }
        self.set_checkpoint_bytes(limit)
    }
    pub fn check_authority(&self, timeout: std::time::Duration) -> Result<u64> {
        if timeout.is_zero() {
            return Err(Error::new(ErrorCode::Invalid, "zero authority timeout"));
        }
        let deadline = std::time::Instant::now()
            .checked_add(timeout)
            .ok_or_else(|| Error::new(ErrorCode::Invalid, "authority deadline overflow"))?;
        // Use the transfer's lock order. Only a real handoff can exclude us
        // here. While the owner is pinned, a coordinator pause is for history.
        let _owner = self
            .store
            .journal_owner
            .try_read()
            .ok_or_else(|| Error::new(ErrorCode::Busy, "Raft handoff in progress"))?;
        // Wait out the current cutoff, but never hold up a collector or
        // transactions behind it while waiting for a fresh quorum.
        let admission = self.store.coordinators.try_read_until(deadline).ok_or_else(|| {
            Error::new(ErrorCode::Busy, "authority deadline expired waiting for history collection")
        })?;
        drop(admission);
        self.store.health()?;
        let observed = self.store.log.replica_status(self.store.owner);
        if !observed.leader {
            return Err(Error::new(ErrorCode::RouteChanged, "replica is not leader"));
        }
        if let Some(host) = self.store.raft.get() {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            host.read_barrier(observed.term, remaining)
                .map_err(|e| Error::new(ErrorCode::RouteChanged, e.to_string()))?;
        }
        self.store.health()?;
        let current = self.store.log.replica_status(self.store.owner);
        if !current.leader || current.term != observed.term || !self.store.log.ready() {
            return Err(Error::new(
                ErrorCode::RouteChanged,
                "replica authority changed or recovery pending",
            ));
        }
        Ok(current.term)
    }
    /// Embedded single-shard groups may manage their own membership. Managed
    /// shards must keep using the manager's durable intent and receipt protocol.
    pub fn change_embedded_membership(
        &self,
        term: u64,
        index: u64,
        change: crate::replication::ReplicaChange,
        timeout: std::time::Duration,
    ) -> Result<()> {
        if timeout.is_zero() {
            return Err(Error::new(ErrorCode::Invalid, "zero membership deadline"));
        }
        let deadline = std::time::Instant::now()
            .checked_add(timeout)
            .ok_or_else(|| Error::new(ErrorCode::Invalid, "membership deadline overflow"))?;
        self.change_embedded_membership_until(term, index, change, deadline)
    }
    /// Include time spent validating the request in the caller's budget.
    pub fn change_embedded_membership_until(
        &self,
        term: u64,
        index: u64,
        mut change: crate::replication::ReplicaChange,
        deadline: std::time::Instant,
    ) -> Result<()> {
        if self.store.membership.get().is_some() || self.store.migration {
            return Err(Error::new(
                ErrorCode::Invalid,
                "membership requires an unmanaged embedded group and deadline",
            ));
        }
        change.normalize()?;
        // Refuse impossible requests before waiting for admission, including
        // the first handoff. The writer still checks the term, index and
        // transition atomically at admission.
        if let Some(status) = self.raft_status() {
            if status.contact_expired {
                return Err(Error::new(
                    ErrorCode::RouteChanged,
                    status
                        .stalled
                        .unwrap_or_else(|| "replica lost contact".into()),
                ));
            }
            if status.is_leader && status.term == term && status.membership.index == index {
                crate::replication::report(status).validate_change(&change)?;
            }
        }
        if !self.store.replica_status().healthy {
            return Err(Error::new(ErrorCode::Fatal, "replica requires recovery"));
        }
        let change = match change {
            crate::replication::ReplicaChange::AddLearner { id, raft, endpoint } => {
                raft_host::MembershipChange::AddLearner(raft_host::Peer { id, address: raft, endpoint })
            }
            crate::replication::ReplicaChange::Promote(id) => {
                raft_host::MembershipChange::Promote(id)
            }
            crate::replication::ReplicaChange::Remove(id) => {
                raft_host::MembershipChange::Remove(id)
            }
        };
        let Some(host) = self.store.raft.get() else {
            if let (Some(log), raft_host::MembershipChange::AddLearner(learner)) =
                (self.store.local.get(), change)
            {
                return log.add_first_learner(&self.store, term, index, learner, deadline);
            }
            return Err(Error::new(ErrorCode::Invalid, "add a first learner before changing Raft membership"));
        };
        let proposal = host
            .change_membership_at_until(term, index, change, deadline)
            .map_err(crate::replication::admission_error)?;
        match proposal.wait_until(deadline) {
            raft_host::ProposalStatus::Applied => Ok(()),
            raft_host::ProposalStatus::Discarded => Err(Error::new(
                ErrorCode::Conflict,
                "membership proposal discarded",
            )),
            _ => Err(Error::new(
                ErrorCode::Unknown,
                "membership outcome uncertain; inspect committed membership",
            )),
        }
    }
}
impl From<&RunningNode> for Handle {
    fn from(node: &RunningNode) -> Self {
        Self {
            store: node.store.clone(),
            schema: node.schema.clone(),
            network: node.network.clone(),
        }
    }
}

pub struct RunningNode {
    #[cfg(feature = "logging")]
    collector: Option<crate::log::history::Collector>,
    server: Option<RunningShard>,
    migration: Option<RunningMigration>,
    pub store: Arc<Store>,
    pub schema: Arc<Schema>,
    pub network: Arc<Network>,
}
#[cfg(feature = "s3-sim")]
pub fn simulation_scope(
    config: &Config,
    scope: sto_rocksdb::Simulator,
) -> Result<sto_rocksdb::Simulator> {
    let owner = config.owner;
    let suffix = match (&config.persistence, &config.replication) {
        (Some(c), None) if c.sync_writes => format!("shard-{owner}/local"),
        (None, Some(c)) if c.sync_writes => format!("shard-{owner}/raft-{}-{}", c.group, c.id),
        _ => {
            return Err(Error::new(
                ErrorCode::Invalid,
                "S3 simulation requires one synchronous journal",
            ))
        }
    };
    let scoped = scope
        .child(&suffix)
        .map_err(|s| Error::new(ErrorCode::Invalid, s))?;
    Ok(scoped)
}

/// The working database and its journal may use the same simulator prefix.
/// Reserve a separate namespace under this shard and replica for the journal.
#[cfg(feature = "s3-sim")]
pub fn journal_placement(
    config: &Config,
    scope: Option<sto_rocksdb::Simulator>,
) -> Result<raft_host::JournalPlacement> {
    let Some(scope) = scope else {
        return Ok(raft_host::JournalPlacement::Local);
    };
    let base = simulation_scope(config, scope)?
        .child("journal")
        .map_err(|s| Error::new(ErrorCode::Invalid, s))?;
    Ok(raft_host::JournalPlacement::Simulation(base))
}

#[cfg(feature = "s3-sim")]
pub fn application_placement(
    config: &Config,
    scope: Option<sto_rocksdb::Simulator>,
) -> Result<sto_rocksdb::Placement> {
    match scope {
        Some(s) => simulation_scope(config, s).map(sto_rocksdb::Placement::Simulation),
        None => Ok(sto_rocksdb::Placement::Local),
    }
}

/// Reconstruct a stopped replica's working store in a fresh location. The log
/// remains locked through publication of the verified cloud generation.
#[cfg(feature = "s3-sim")]
pub fn rebuild_s3(
    config: &Config,
    token: &crate::log::RecoveryIdentity,
    destination: &std::path::Path,
    scope: sto_rocksdb::Simulator,
) -> Result<raft_host::Position> {
    rebuild_simulated(config, token, destination, Some(scope), None)
}

/// Rebuild into either application placement while retaining the existing
/// journal. Omitting the application scope rolls working data back to local.
#[cfg(feature = "s3-sim")]
pub fn rebuild_simulated(
    config: &Config,
    token: &crate::log::RecoveryIdentity,
    destination: &std::path::Path,
    application: Option<sto_rocksdb::Simulator>,
    journal: Option<sto_rocksdb::Simulator>,
) -> Result<raft_host::Position> {
    let journal = journal_placement(config, journal)?;
    let placement = application_placement(config, application)?;
    crate::log::rebuild_with_journal(config, token, destination, &journal, |image, p| {
        let sto_rocksdb::Placement::Simulation(base) = placement else {
            return Ok(());
        };
        import_rebuilt(destination, image, p, &base)
    })
}

#[cfg(feature = "s3-sim")]
fn import_rebuilt(
    destination: &std::path::Path,
    image: &std::path::Path,
    p: raft_host::Position,
    base: &sto_rocksdb::Simulator,
) -> Result<()> {
    sto_rocksdb::import_rebuilt_s3(
        destination,
        image,
        sto_rocksdb::Position {
            index: p.index,
            term: p.term,
        },
        base,
    )
    .map_err(crate::log::ownership::data_error)
}

#[cfg(all(test, feature = "s3-sim"))]
#[test]
fn import_distinguishes_damaged_selector_from_temporary_read_failure() {
    let tmp = tempfile::tempdir().unwrap();
    let destination = tmp.path().join("rebuilt");
    let root = sto_rocksdb::control_path(&destination);
    let image = root.join("generation-0");
    let scope = sto_rocksdb::Simulator::new(1, "test", "rebuild").unwrap();
    let import = || import_rebuilt(&destination, &image, Default::default(), &scope);
    std::fs::create_dir(&root).unwrap();
    assert_eq!(import().unwrap_err().code, ErrorCode::Corruption);
    std::fs::create_dir(root.join("CURRENT")).unwrap();
    assert_eq!(import().unwrap_err().code, ErrorCode::Fatal);
    std::fs::remove_dir(root.join("CURRENT")).unwrap();
    std::fs::write(root.join("CURRENT"), "../foreign").unwrap();
    assert_eq!(import().unwrap_err().code, ErrorCode::Corruption);
}

// The group owns its member names as soon as the parent intent is durable,
// including the interval before the first member controller exists.
#[cfg(any(feature = "logging", feature = "rocksdb-engine"))]
pub(crate) fn standalone_lease(
    path: &std::path::Path,
    create: bool,
) -> Result<Option<std::fs::File>> {
    use std::{fs, io::ErrorKind, path::Path};
    let storage = |e: std::io::Error| Error::new(ErrorCode::Fatal, e.to_string());
    let path = std::path::absolute(path).map_err(storage)?;
    let Some(root) = path
        .parent()
        .filter(|p| p.ends_with("databases"))
        .and_then(Path::parent)
    else {
        return Ok(None);
    };
    // A group takes the same lock exclusively before checking for an empty
    // root. Keep it shared through acquisition of this member's controller.
    // Once the controller exists an unrelated group cannot claim this root.
    if create {
        fs::create_dir_all(root).map_err(storage)?;
    }
    let lease = fs::File::open(root).map_err(storage)?;
    lease.try_lock_shared().map_err(|e| {
        let e = std::io::Error::from(e);
        if e.kind() == ErrorKind::WouldBlock {
            Error::new(ErrorCode::Busy, "database group directory is locked")
        } else {
            storage(e)
        }
    })?;
    for name in ["GROUP.creating", "GROUP"] {
        match fs::symlink_metadata(root.join(name)) {
            Ok(_) => {
                return Err(Error::new(
                    ErrorCode::Corruption,
                    "database belongs to a database group",
                ))
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(storage(e)),
        }
    }
    Ok(Some(lease))
}

#[cfg(feature = "rocksdb-engine")]
fn volatile_database(
    config: &Config,
    path: &std::path::Path,
    placement: sto_rocksdb::Placement,
) -> Result<Arc<sto_rocksdb::Database>> {
    use sto_rocksdb::recovery::{Creation, Directory, Inspection};
    let convert = |e: sto_rocksdb::Error| {
        let code = match e {
            sto_rocksdb::Error::Corruption(_) => ErrorCode::Corruption,
            sto_rocksdb::Error::Busy(_) => ErrorCode::Busy,
            _ => ErrorCode::Fatal,
        };
        Error::new(code, e.to_string())
    };
    let _parent = standalone_lease(path, true)?;
    let directory = Directory::acquire(path, true).map_err(convert)?;
    let selected = directory.selected().map_err(convert)?;
    let identity = encode(&(b"MAKO-VOLATILE", config.storage_identity()?))?;
    let record = match directory.creation().map_err(convert)? {
        Some(record) if record.settings == identity && record.journal.is_none() => record,
        None if !selected => Creation::new(identity).map_err(convert)?,
        _ => {
            return Err(Error::new(
                ErrorCode::Corruption,
                "database creation mode or schema mismatch",
            ))
        }
    };
    let owner = config.owner.into();
    let tables = config.native_tables()?;
    if selected {
        let reader =
            Inspection::locked(directory, owner, false, &placement, None).map_err(convert)?;
        if reader.evidence.database_id().map_err(convert)? != record.id {
            return Err(Error::new(
                ErrorCode::Corruption,
                "volatile database ID mismatch",
            ));
        }
        reader.reopen(Some(&tables)).map_err(convert)
    } else {
        directory
            .create(record, owner, false, Some(&tables), placement)
            .map_err(convert)
    }
}

impl RunningNode {
    pub fn start(config: Config) -> Result<Self> {
        Self::start_inner(
            config,
            #[cfg(any(feature = "logging", feature = "rocksdb-engine"))]
            sto_rocksdb::Placement::Local,
            #[cfg(feature = "logging")]
            raft_host::JournalPlacement::Local,
            #[cfg(feature = "logging")]
            false,
        )
    }

    /// The embedded API can request a disk barrier per transaction. Server
    /// front ends keep their existing per-record durability contract.
    #[cfg(feature = "logging")]
    pub fn start_embedded(config: Config) -> Result<Self> {
        Self::start_inner(
            config,
            sto_rocksdb::Placement::Local,
            raft_host::JournalPlacement::Local,
            true,
        )
    }

    #[cfg(feature = "s3-sim")]
    pub fn start_s3(config: Config, scope: sto_rocksdb::Simulator) -> Result<Self> {
        Self::start_simulated(config, Some(scope), None)
    }

    /// Select the working store and this shard's journal independently.
    #[cfg(feature = "s3-sim")]
    pub fn start_simulated(
        config: Config,
        application: Option<sto_rocksdb::Simulator>,
        journal: Option<sto_rocksdb::Simulator>,
    ) -> Result<Self> {
        let placement = application_placement(&config, application)?;
        let journal = journal_placement(&config, journal)?;
        Self::start_inner(config, placement, journal, false)
    }

    fn start_inner(
        mut config: Config,
        #[cfg(any(feature = "logging", feature = "rocksdb-engine"))]
        placement: sto_rocksdb::Placement,
        #[cfg(feature = "logging")] journal: raft_host::JournalPlacement,
        #[cfg(feature = "logging")] embedded: bool,
    ) -> Result<Self> {
        crate::manager::configure(&mut config)?;
        let schema = config.schema()?;
        #[cfg(not(feature = "logging"))]
        if config.replication.is_some() || config.persistence.is_some() {
            return Err(Error::new(
                ErrorCode::Invalid,
                "this executable was built without native Raft support",
            ));
        }
        #[cfg(feature = "logging")]
        let log_timeout = std::time::Duration::from_secs(10);
        #[cfg(feature = "logging")]
        let durable = (config.persistence.is_some() || config.replication.is_some())
            .then(|| crate::log::Log::<crate::log::Mode>::with_placement(log_timeout, &journal))
            .transpose()?;
        let volatile = || {
            Arc::new(MemoryLog::for_database(
                config.owner,
                config.nodes == 1 && !config.migration,
            ))
        };
        let log: Arc<dyn CommitLog> = {
            #[cfg(feature = "logging")]
            if let Some(log) = &durable {
                log.clone()
            } else {
                volatile()
            }
            #[cfg(not(feature = "logging"))]
            {
                volatile()
            }
        };
        #[cfg(feature = "logging")]
        let (mut native, checked) = if let Some(root) = config
            .persistence
            .as_ref()
            .map(|c| &c.directory)
            .or_else(|| config.replication.as_ref().map(|c| &c.directory))
        {
            use crate::log::ownership::{corrupt, inspect, journal_error, Open, Request};
            let data = match &config.engine {
                EngineConfig::Masstree => root.join("data"),
                EngineConfig::RocksDb { directory, .. } => directory.clone(),
            };
            if root.join("rows").try_exists().map_err(journal_error)?
                || root.join("raft").try_exists().map_err(journal_error)?
                || (root
                    .join("log.bootstrap")
                    .try_exists()
                    .map_err(journal_error)?
                    && !sto_rocksdb::control_path(&data)
                        .join("CURRENT")
                        .try_exists()
                        .map_err(journal_error)?)
            {
                return Err(corrupt(
                    "unsupported RocksDB image; restore current-format data and log together",
                ));
            }
            let mut mode = config.log_mode()?;
            let sync = match &mode {
                crate::log::Mode::Local(c) => c.sync_writes,
                crate::log::Mode::Raft(c) => c.sync_writes,
            };
            let open = inspect(
                Request::Startup(&mut mode),
                &journal,
                &data,
                &placement,
                config.owner,
                &schema,
                &config.storage_identity()?,
            )?;
            // A move advances the membership index reserved by a manager
            // request. Read again under both leases, when the sole voter
            // cannot serve a new request against the old index.
            if let (Some(manager), crate::log::Mode::Raft(cfg), Open::Selected(_, Some(plan))) =
                (&config.manager, &mode, &open)
            {
                if plan.moves_singleton(cfg) {
                    manager.check_replica_move(config.owner)?;
                }
            }
            let mut open = open;
            // Independent shard journals cannot share a power-loss cut.
            if embedded
                && sync
                && config.nodes == 1
                && !config.migration
                && config.manager.is_none()
                && matches!(mode, crate::log::Mode::Local(_))
            {
                match &mut open {
                    Open::Fresh(directory, _) => directory.enable_local_journal(),
                    Open::Selected(data, plan) if plan.as_ref().is_none_or(|p| p.direct()) => {
                        data.enable_local_journal()
                    }
                    _ => {}
                }
            }
            let (db, binding) = open.database(
                config.owner,
                sync,
                Some(&config.native_tables()?),
                placement.clone(),
            )?;
            (Some(db), binding)
        } else {
            (None, None)
        };
        let database = match &config.engine {
            EngineConfig::Masstree | EngineConfig::RocksDb { masstree: true, .. } => {
                #[cfg(feature = "masstree-engine")]
                {
                    mako_storage_masstree::database().map_err(engine)?
                }
                #[cfg(not(feature = "masstree-engine"))]
                {
                    return Err(Error::new(
                        ErrorCode::Invalid,
                        "Masstree data engine is not compiled into this executable",
                    ));
                }
            }
            EngineConfig::RocksDb { directory, .. } => {
                #[cfg(feature = "rocksdb-engine")]
                {
                    #[cfg(feature = "logging")]
                    let inspected = native.take();
                    #[cfg(not(feature = "logging"))]
                    let inspected = None;
                    let db = match inspected {
                        Some(db) => db,
                        None => volatile_database(&config, directory, placement)?,
                    };
                    if config.volatile {
                        db.complete_bootstrap()
                            .map_err(|e| Error::new(ErrorCode::Fatal, e.to_string()))?;
                    }
                    mako_storage_rocksdb::wrap_database(db).map_err(engine)?
                }
                #[cfg(not(feature = "rocksdb-engine"))]
                {
                    let _ = directory;
                    return Err(Error::new(
                        ErrorCode::Invalid,
                        "RocksDB data engine is not compiled into this executable",
                    ));
                }
            }
        };
        let store = Store::with_engine(config.owner, config.migration, log, database)?;
        {
            let mut loader = store.database.worker().map_err(engine)?;
            for spec in &config.tables {
                let warehouses: Box<dyn Iterator<Item = u32>> = if spec.warehouse && config.owner >= config.nodes {
                    Box::new(std::iter::empty())
                } else if spec.warehouse {
                    Box::new(
                        config.owner * config.warehouses_per_shard + 1
                            ..=(config.owner + 1) * config.warehouses_per_shard,
                    )
                } else {
                    Box::new(std::iter::once(0))
                };
                for warehouse in warehouses {
                    let key = TableKey {
                        table: spec.id,
                        warehouse,
                    };
                    store.open(&mut loader, key, schema.log_id(key)?)?;
                }
            }
            if config.migration && (config.persistence.is_some() || config.replication.is_some()) {
                store.open(
                    &mut loader,
                    crate::migration::CONTROL_TABLE,
                    crate::migration::CONTROL_LOG_ID,
                )?;
            }
            for chunk in config.initial.chunks(128) {
                let mut tx = loader.begin().map_err(engine)?;
                for row in chunk {
                    let table = store.table(TableKey {
                        table: row.table,
                        warehouse: row.warehouse,
                    })?;
                    tx.put(&table.tree, &row.key, &row.value).map_err(engine)?;
                }
                tx.commit().map_err(engine)?;
            }
        }
        if config.migration {
            schema.install()?;
        }
        // Own shutdown before the first live driver can queue replay. On a
        // later failure Drop joins it while this thread still owns the store.
        let mut node = Self {
            #[cfg(feature = "logging")]
            collector: None,
            server: None,
            migration: None,
            store,
            schema,
            network: Arc::new(Network::default()),
        };
        let store = &node.store;
        let schema = &node.schema;
        #[cfg(feature = "logging")]
        if let Some(log) = &durable {
            let mode = config.log_mode()?;
            let identity = config.storage_identity()?;
            let backing = match store.database.persistent() {
                Some(application) => application,
                None => {
                    mako_storage_rocksdb::wrap_backing(native.take().expect("inspected backing"))
                }
            };
            if backing.initial_state_id().map_err(engine)? != [0;32]
                && backing.position().map_err(engine)?.index == 0 {
                for spec in &config.tables {
                    if !spec.warehouse && spec.kind != crate::migration::Kind::Replicated && spec.initial_owner != config.owner {
                        let id = schema.log_id(TableKey { table:spec.id, warehouse:0 })?;
                        if !backing.page(id,None,1).map_err(engine)?.rows.is_empty() {
                            return Err(Error::new(ErrorCode::Invalid,"adopted rows belong to another shard; partition the initial database before bootstrap"));
                        }
                    }
                }
            }
            let backing = Some(crate::log::Backing {
                application: backing,
                checked,
                expiry_start: crate::log::ExpiryStart::AfterListener,
            });
            let founder = matches!(&mode, crate::log::Mode::Local(_))
                || matches!(&mode, crate::log::Mode::Raft(c) if c.namespace.is_some());
            log.start_backing(
                mode,
                store,
                schema.clone(),
                identity,
                backing,
                Default::default(),
            )?;
            // These are local defaults for the finished database. Ordered
            // settings restored by the log take precedence over them.
            let history = match &config.engine {
                EngineConfig::Masstree => HistoryOptions::default(),
                EngineConfig::RocksDb { history, .. } => *history,
            };
            let history_scope = if config.nodes > 1 || config.migration {
                crate::history::Scope::Multiple
            } else {
                crate::history::Scope::Single
            };
            store.history.configure(history_scope, history);
            if let Some(replica) = &config.replication {
                let group = log.status()?.group;
                if let Some(manager) = &config.manager {
                    if group != replica.group {
                        manager.bind_founder(
                            config.owner,
                            replica.transaction_endpoint(&config.listen),
                            replica.group,
                            group,
                        )?;
                    }
                }
                if let Some(route) = config.replica_groups.get_mut(&config.owner) {
                    route.group = group;
                }
            }
            if founder {
                let status = log.status()?;
                let me = status.membership.voters.iter().chain(&status.membership.learners)
                    .find(|p| p.id == status.node)
                    .ok_or_else(|| Error::new(ErrorCode::Invalid, "replica no longer a member"))?;
                if !me.endpoint.is_empty() {
                    // On restart the durable directory owns both founder addresses.
                    config.listen = me.endpoint.clone();
                }
                store
                    .local
                    .set(log.clone())
                    .map_err(|_| Error::new(ErrorCode::Invalid, "duplicate singleton control"))?;
                log.recover_local(store, &node.network)?;
            }
        }
        let network = &node.network;
        if let Some(manager) = &config.manager {
            crate::membership::Membership::attach(
                store,
                manager.clone(),
                config.workers,
                network.clone(),
            )?;
        }
        #[cfg(all(test, feature = "logging", feature = "rocksdb-engine"))]
        crate::log::startup::before_listener(store);
        node.server = Some(RunningShard::start_with_gateway(
            store.clone(),
            network.clone(),
            &config.listen,
            config.nodes,
            config.workers,
            config.queue_capacity,
            gateway::Config {
                schema: schema.clone(),
                endpoints: config.peers.clone(),
                replicas: config.replica_groups.clone(),
                workers: config.gateway_workers as usize,
            },
        )?);
        let endpoint = config
            .replication
            .as_ref()
            .map(|r| r.transaction_endpoint(node.address()))
            .filter(|endpoint| !endpoint.is_empty())
            .unwrap_or_else(|| node.address())
            .to_owned();
        *store.endpoint.write() = Some(endpoint.clone());
        config.peers.insert(config.owner, endpoint);
        if config.migration {
            node.migration = Some(RunningMigration::start_with_replicas(
                node.store.clone(),
                node.schema.clone(),
                node.network.clone(),
                config.peers,
                config.replica_groups,
                config.manager.clone().ok_or_else(||Error::new(ErrorCode::Invalid,"migration requires a separate manager"))?,
            )?);
        }
        // Creation, recovery and listener startup must all succeed before
        // the first timer can propose expiry or a history change.
        #[cfg(feature = "logging")]
        if let Some(log) = &durable {
            log.start_expiry(&node.store)?;
            node.collector = Some(crate::log::history::Collector::start(
                &node.store,
                log,
                std::time::Duration::from_secs(3600),
            )?);
        }
        Ok(node)
    }
    pub fn address(&self) -> &str {
        self.server.as_ref().expect("running node").address()
    }
    pub fn ready(&self) -> bool {
        self.store.log.ready() && self.migration.as_ref().is_none_or(RunningMigration::ready)
    }
    pub fn health(&self) -> Result<()> {
        self.store.health()
    }
    pub fn shutdown(&mut self) {
        #[cfg(feature = "logging")]
        if let Some(collector) = &mut self.collector {
            collector.request_stop();
        }
        self.server.take();
        self.store.shutdown();
        self.migration.take();
        self.store.log.shutdown();
        #[cfg(feature = "logging")]
        self.collector.take();
    }
}
impl Drop for RunningNode {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(all(test, feature = "logging", feature = "rocksdb-engine"))]
#[test]
fn cold_flush_requires_a_new_cutoff_and_idle_polls_do_not_grow_the_log() {
    use std::time::{Duration, Instant};
    let root = tempfile::tempdir().unwrap();
    let config: Config = serde_json::from_value(serde_json::json!({
        "engine":{"kind":"rocksdb","directory":root.path().join("data"),"history":{"window":0}},
        "persistence":{"directory":root.path(),"create":true,"sync_writes":true},
        "owner":0,"nodes":1,"listen":mako_test_ports::address(),
        "tables":[{"id":1,"name":"default","kind":"governed","warehouse":false,"initial_owner":0}]
    }))
    .unwrap();
    let mut node = RunningNode::start(config).unwrap();
    // Use the normal one-second polling loop. Compress only the hour.
    node.collector.take();
    let store = &node.store;
    let log = store.local.get().unwrap();
    let interval = Duration::from_secs(2);
    node.collector = Some(crate::log::history::Collector::start(store, log, interval).unwrap());
    let entries = || {
        store
            .log
            .storage_property("rocksdb.num-entries-active-mem-table")
            .unwrap()
    };
    let mut lane = store.database.worker().unwrap();
    let mut client = crate::client::Client::new(
        node.network.clone(),
        Default::default(),
        Stream { node: 0, worker: 1 },
        0,
        Duration::from_secs(5),
    )
    .unwrap();
    let mut write = |value: &[u8]| {
        client
            .run(store.clone(), &mut lane, |tx| {
                tx.mutate_routed(
                    &node.schema,
                    TableKey {
                        table: 1,
                        warehouse: 0,
                    },
                    Mutation::Put,
                    b"k",
                    value,
                )
            })
            .unwrap();
    };
    let wait_for_flush = || {
        let deadline = Instant::now() + Duration::from_secs(20);
        while entries() != Some(0) {
            assert!(
                Instant::now() < deadline,
                "collector did not flush the idle table"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    let window = |value| {
        store
            .log
            .history(Some(HistoryOptions {
                window: Some(value),
                ..Default::default()
            }))
            .unwrap()
    };

    write(b"initial");
    wait_for_flush();
    let cut = log.history(None).unwrap().cutoff;
    assert!(!cut.is_zero());
    let tip = log.status().unwrap().applied;
    std::thread::sleep(interval + Duration::from_millis(200));
    assert_eq!(log.status().unwrap().applied, tip);
    window(HistoryWindow::KeepAll);
    write(b"next");
    std::thread::sleep(interval + Duration::from_millis(200));
    assert_eq!(log.history(None).unwrap().cutoff, cut);
    assert_eq!(entries(), Some(1), "repeated flush at the same cutoff");

    window(HistoryWindow::Seconds(0));
    wait_for_flush();
    assert!(log.history(None).unwrap().cutoff > cut);
}
