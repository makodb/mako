//! Affine coordinator lanes. Only owned commands and results cross threads.
use crate::{
    backend::{Backend, Session},
    *,
};
use mako_runtime::{
    client::{self, Client},
    migration::{Kind, TableSpec},
    node::{group::RunningGroup, Config, EngineConfig, Handle, PersistenceConfig, RunningNode},
    storage, wire as w,
};
use std::{
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, SyncSender},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

pub(crate) mod group;

#[cfg(test)]
mod read_tests;

impl DB {
    /// Open an embedded data shard using the separate manager's catalog and
    /// topology. Returns after listener startup; call wait_ready after starting
    /// the other configured data shards. The manager never owns these rows.
    pub fn open_shard<P: AsRef<Path>>(
        options: &Options,
        path: P,
        owner: u32,
        listen: String,
        manager: mako_runtime::manager::Connection,
    ) -> Result<Self> {
        if options.replication.is_some() {
            return Err(Error::invalid(
                "managed shards use manager replica configuration",
            ));
        }
        let path = path.as_ref();
        let control = mako_runtime::node::native_data_control_path(path);
        let managed = file_exists(&control.join("CURRENT"))?;
        let pending = file_exists(&control.join("ADOPTING"))?;
        let exists = managed || file_exists(&path.join("CURRENT"))?;
        if options.error_if_exists && exists {
            return Err(Error::invalid("database already exists"));
        }
        if !exists && !pending && !options.create {
            return Err(Error::invalid("database missing; enable create_if_missing"));
        }
        if managed
            && !pending
            && !control
                .join("node/log/FORMAT")
                .try_exists()
                .map_err(io_error)?
        {
            return Err(Error::new(
                ErrorKind::Corruption,
                "Mako transaction log missing",
            ));
        }
        let db = Self::open_config(Config {
            manager: Some(manager),
            owner,
            nodes: 1,
            listen,
            engine: EngineConfig::RocksDb {
                directory: path.to_path_buf(),
                masstree: options.masstree,
                history: options.history,
            },
            tables: Vec::new(),
            workers: options.max_transactions,
            gateway_workers: 1,
            queue_capacity: 64,
            warehouses_per_shard: 0,
            peers: BTreeMap::new(),
            migration: true,
            initial: Vec::new(),
            replication: None,
            persistence: Some(PersistenceConfig {
                directory: control.join("node"),
                create: !managed || pending,
                sync_writes: true,
            }),
            volatile: false,
            replica_groups: BTreeMap::new(),
        })?;
        if let Some(limit) = options.checkpoint_bytes {
            db.backend.set_checkpoint_bytes(limit, true)?;
        }
        Ok(db)
    }

    pub fn open_default<P: AsRef<Path>>(path: P) -> Result<Self> {
        let mut options = Options::default();
        options.create_if_missing(true);
        Self::open(&options, path)
    }
    pub fn open<P: AsRef<Path>>(options: &Options, path: P) -> Result<Self> {
        Self::open_cf(options, path, [DEFAULT_COLUMN_FAMILY_NAME])
    }
    pub fn open_cf<P, I, N>(options: &Options, path: P, families: I) -> Result<Self>
    where
        P: AsRef<Path>,
        I: IntoIterator<Item = N>,
        N: AsRef<str>,
    {
        if let Some(replication) = &options.replication {
            replication.validate()?;
        }
        let path = path.as_ref();
        let sidecar = mako_runtime::node::native_data_control_path(path);
        let managed = file_exists(&sidecar.join("CURRENT"))?;
        let exists = managed || file_exists(&path.join("CURRENT"))?;
        let pending = file_exists(&sidecar.join("ADOPTING"))?;
        if !managed
            && exists
            && options
                .replication
                .as_ref()
                .is_some_and(|r| !r.initial_voters.contains(&r.replica_id))
        {
            return Err(Error::invalid("new learner must start in an empty directory"));
        }
        let node_directory = sidecar.join("node");
        if managed
            && !pending
            && !node_directory
                .join("log/FORMAT")
                .try_exists()
                .map_err(io_error)?
        {
            return Err(Error::new(
                ErrorKind::Corruption,
                "Mako transaction log missing; restore data and log together",
            ));
        }
        if exists && options.error_if_exists {
            return Err(Error::invalid("database already exists"));
        }
        if !exists && !pending && !options.create {
            return Err(Error::invalid(
                "database is missing; enable create_if_missing",
            ));
        }
        if !exists
            && !pending
            && path.try_exists().map_err(io_error)?
            && has_entry(std::fs::read_dir(path).map_err(io_error)?)?
        {
            return Err(Error::invalid(
                "nonempty directory is not a Mako RocksDB database",
            ));
        }
        let mut config =
            Self::raw_config(options, path, node_directory, !managed || pending, families)?;
        let mut peers = Vec::new();
        if let Some(replication) = &options.replication {
            peers = replication.peers.clone();
            if replication.initial_voters == [replication.replica_id] {
                // The original voter allocates the group, and its log supplies
                // the directory. While it is alone, an open with other
                // addresses saves them before this server listens.
                config.replication.as_mut().expect("configured replica").group = 0;
            } else {
                config.replica_groups.insert(
                    0,
                    w::ReplicaSet {
                        group: replication.group_id,
                        endpoints: peers
                            .iter()
                            .filter(|p| replication.initial_voters.contains(&p.id))
                            .map(|p| p.transaction_address.clone())
                            .collect(),
                    },
                );
            }
        }
        let db = Self::open_config_with_peers(config, peers)?;
        if let Some(limit) = options.checkpoint_bytes {
            db.backend.set_checkpoint_bytes(limit, true)?;
        }
        if options.replication.is_none() {
            // A plain open can start the direct writer or resume a grown group.
            // Neither path has a ReplicationConfig to carry these limits.
            if options.promotion != PromotionLimits::default() {
                db.set_promotion_limits(options.promotion)?;
            }
            let s = db.replica_status()?;
            if s.voters.len() == 1 && s.learners.is_empty() && s.removed.is_empty() {
                db.wait_ready(TIMEOUT)?;
            }
        }
        Ok(db)
    }

    // Standalone databases and group members share the raw column-family
    // schema and log configuration. Only standalone replicas need RPC routing.
    fn raw_config(
        options: &Options,
        path: &Path,
        node_directory: PathBuf,
        create: bool,
        families: impl IntoIterator<Item = impl AsRef<str>>,
    ) -> Result<Config> {
        let mut names = BTreeSet::new();
        for name in families {
            let name = name.as_ref();
            if name.is_empty() || name.contains('\0') || !names.insert(name.to_owned()) {
                return Err(Error::invalid("invalid or duplicate column family name"));
            }
        }
        names.remove(DEFAULT_COLUMN_FAMILY_NAME);
        let names = std::iter::once(DEFAULT_COLUMN_FAMILY_NAME.to_owned()).chain(names);
        let tables = names
            .enumerate()
            .map(|(i, name)| TableSpec {
                id: i as u64 + 1,
                name,
                kind: Kind::Governed,
                warehouse: false,
                initial_owner: 0,
            })
            .collect();
        let mut config = Config {
            manager: None,
            engine: EngineConfig::RocksDb {
                directory: path.to_path_buf(),
                masstree: options.masstree,
                history: options.history,
            },
            owner: 0,
            nodes: 1,
            listen: "127.0.0.1:0".into(),
            tables,
            workers: options.max_transactions,
            gateway_workers: 1,
            queue_capacity: 64,
            warehouses_per_shard: 0,
            peers: BTreeMap::new(),
            migration: false,
            initial: Vec::new(),
            replication: None,
            persistence: Some(PersistenceConfig {
                directory: node_directory.clone(),
                create,
                sync_writes: true,
            }),
            volatile: false,
            replica_groups: BTreeMap::new(),
        };
        if let Some(replication) = &options.replication {
            let peer = replication
                .peers
                .iter()
                .find(|p| p.id == replication.replica_id)
                .expect("validated local replica");
            config.listen = peer.transaction_address.clone();
            config.persistence = None;
            config.replication = Some(mako_runtime::node::ReplicaConfig {
                promotion: options.promotion,
                group: replication.group_id,
                id: replication.replica_id,
                listen: peer.raft_address.clone(),
                address: Some(peer.raft_address.clone()),
                directory: node_directory,
                peers: replication
                    .peers
                    .iter()
                    .filter(|p| replication.initial_voters.contains(&p.id))
                    .map(|p| mako_runtime::node::ReplicaPeer {
                        id: p.id,
                        address: p.raft_address.clone(),
                        endpoint: p.transaction_address.clone(),
                    })
                    .collect(),
                create,
                sync_writes: true,
            });
        }
        Ok(config)
    }
    /// Wait for storage and migration readiness. Manager membership separately
    /// controls admission; a Joining or Draining shard cannot start transactions.
    /// Followers remain open and replicate even if this deadline expires.
    /// Do not retry unknown bodies.
    pub fn wait_ready(&self, timeout: Duration) -> Result<()> {
        let deadline = Instant::now()
            .checked_add(timeout)
            .ok_or_else(|| Error::invalid("readiness deadline overflow"))?;
        while !self.ready() {
            if Instant::now() >= deadline {
                return Err(Error::new(ErrorKind::TryAgain, "coordinator is not ready"));
            }
            thread::sleep(Duration::from_millis(10));
        }
        Ok(())
    }
    /// Start one distributed shard. Every raw schema table is a column family.
    /// All shards use the same schema and worker count; peers supply routing.
    /// Returns after listener startup, without waiting for a Raft quorum.
    /// The returned DB owns listeners, workers and orderly shutdown.
    pub fn open_config(config: Config) -> Result<Self> {
        Self::open_config_with_peers(config, Vec::new())
    }
    fn open_config_with_peers(mut config: Config, replica_peers: Vec<ReplicaPeer>) -> Result<Self> {
        mako_runtime::manager::configure(&mut config).map_err(convert)?;
        config.schema().map_err(convert)?;
        if config.volatile
            || config
                .tables
                .iter()
                .any(|t| t.warehouse || t.name.contains('\0') || t.kind == Kind::Replicated)
            || !config
                .tables
                .iter()
                .any(|t| t.name == DEFAULT_COLUMN_FAMILY_NAME)
            || config.persistence.as_ref().is_some_and(|c| !c.sync_writes)
            || config.replication.as_ref().is_some_and(|c| !c.sync_writes)
            || (0..config.nodes).any(|owner| {
                owner != config.owner
                    && !config.peers.contains_key(&owner)
                    && !config.replica_groups.contains_key(&owner)
            })
        {
            return Err(Error::invalid("RocksDB API requires a sync-capable journal, raw tables including default, and complete peer routing"));
        }
        let (owner, node) = NodeOwner::start(config.clone())?;
        Self::from_running(Owner::Standalone(owner), node, config, replica_peers)
    }

    fn from_running(
        owner: Owner,
        node: Handle,
        config: Config,
        replica_peers: Vec<ReplicaPeer>,
    ) -> Result<Self> {
        Self::from_backend(Arc::new(Native::new(owner, node, config, replica_peers)))
    }
}

impl Native {
    fn new(
        owner: Owner,
        node: Handle,
        mut config: Config,
        replica_peers: Vec<ReplicaPeer>,
    ) -> Self {
        if let (Some(route), Some(status)) = (
            config.replica_groups.get_mut(&config.owner),
            node.raft_status(),
        ) {
            route.group = status.group;
        }
        let lanes = Lanes {
            slots: vec![Lane::Free; config.workers as usize],
            waiting: 0,
        };
        Self(Arc::new(Shared {
            node,
            owner,
            config,
            lanes: Mutex::new(lanes),
            timed_out_reads: Mutex::default(),
            session: client::ClientSession::default(),
            recovered_term: Mutex::new(None),
            replica_peers,
        }))
    }
}

enum Owner {
    Standalone(NodeOwner),
    Group(Arc<RunningGroup>),
}

#[derive(Clone, Copy)]
enum Lane {
    Free,
    Starting,
    Active,
    Pending(TransactionId),
    // A read cannot have a saved decision. An unconfirmed participant
    // release still fences its stream, without exposing an ID to resolve.
    ReadFenced,
    Resolving,
}
struct Lanes {
    slots: Vec<Lane>,
    waiting: usize,
}
impl Lanes {
    fn busy(&self, mode: &Mode) -> Error {
        if matches!(mode, Mode::Read(_)) && self.slots.iter().any(|s| matches!(s, Lane::ReadFenced))
        {
            return Error::read_interrupted();
        }
        Error::new(
            ErrorKind::Busy,
            "all coordinator streams are occupied or awaiting resolution",
        )
    }
}
struct Shared {
    node: Handle,
    owner: Owner,
    config: Config,
    lanes: Mutex<Lanes>,
    timed_out_reads: Mutex<Vec<JoinHandle<()>>>,
    session: client::ClientSession,
    recovered_term: Mutex<Option<u64>>,
    replica_peers: Vec<ReplicaPeer>,
}
/// The last handle is gone. Give up its session, unless a transaction in it
/// still has no known result: that one must stay available to `resolve`.
/// A panic is no clean shutdown, so its results stay until they expire.
impl Drop for Shared {
    fn drop(&mut self) {
        // Without a quorum the session expires instead of delaying shutdown.
        const AUTHORITY: Duration = Duration::from_secs(1);
        if !thread::panicking()
            && self.session.is_open()
            && self.node.check_authority(AUTHORITY).is_ok()
        {
            let _ = self.session.close();
        }
    }
}
impl Shared {
    fn finish_read_later(&self, thread: JoinHandle<()>) {
        let mut reads = self.timed_out_reads.lock().expect("read cleanup");
        // Keep only workers that can still own the database. A slow read
        // must not make another caller wait past its deadline.
        reads.retain(|read| !read.is_finished());
        reads.push(thread);
    }

    fn start_lane(&self, mode: &Mode) -> Result<Option<usize>> {
        // Count arrivals before waiting for the journal handoff. Leave the
        // actual slots free for recovery to reserve any unresolved streams.
        {
            let mut lanes = self.lanes.lock().expect("coordinator lanes");
            lanes
                .slots
                .iter()
                .filter(|lane| matches!(lane, Lane::Free))
                .nth(lanes.waiting)
                .ok_or_else(|| lanes.busy(mode))?;
            lanes.waiting += 1;
        }
        // The journal handoff can block. For a plain read, let the bounded
        // lane worker wait for it while the caller observes its deadline.
        if matches!(mode, Mode::Read(_)) {
            return Ok(None);
        }
        self.claim_lane(mode).map(Some)
    }

    fn claim_lane(&self, mode: &Mode) -> Result<usize> {
        let recovered = self.reserve_recovered_streams(mode);
        let mut lanes = self.lanes.lock().expect("coordinator lanes");
        lanes.waiting -= 1;
        recovered?;
        let index = lanes
            .slots
            .iter()
            .position(|lane| matches!(lane, Lane::Free))
            .ok_or_else(|| lanes.busy(mode))?;
        lanes.slots[index] = Lane::Starting;
        Ok(index)
    }

    fn reserve_recovered_streams(&self, mode: &Mode) -> Result<()> {
        let Some(term) = self.node.coordinator_term() else {
            return Err(Error::new(
                ErrorKind::TryAgain,
                "replica is not coordinator authority",
            ));
        };
        let mut recovered = self
            .recovered_term
            .lock()
            .expect("coordinator recovery term");
        if mode.expired() {
            return Err(Error::read_interrupted());
        }
        if *recovered == Some(term) {
            return Ok(());
        }
        // Defer the authoritative journal read until this replica has authority.
        // Opening followers must not depend on a quorum already being present.
        let entries = self
            .node
            .store
            .journal
            .entries()
            .map_err(|e| mode.convert(e))?;
        let mut lanes = self.lanes.lock().expect("coordinator lanes");
        for entry in entries {
            if entry.unresolved() && entry.transaction.id.coordinator == self.config.owner {
                let id = entry.transaction.id;
                let lane = lanes
                    .slots
                    .get_mut(id.worker as usize)
                    .ok_or_else(|| Error::invalid("recovered stream exceeds configured workers"))?;
                if matches!(lane, Lane::Free) {
                    *lane = Lane::Pending(id);
                }
            }
        }
        *recovered = Some(term);
        Ok(())
    }
}
// SRPC's listener is affine as well. Construct and destroy RunningNode on its
// owner thread; only its already thread-safe Handle crosses that boundary.
struct NodeOwner {
    ready: Arc<std::sync::atomic::AtomicBool>,
    stop: SyncSender<()>,
    thread: Option<JoinHandle<()>>,
}
impl NodeOwner {
    fn start(config: Config) -> Result<(Self, mako_runtime::node::Handle)> {
        use std::sync::atomic::{AtomicBool, Ordering};
        let (stop, stopped) = mpsc::sync_channel(1);
        let (ready, wait) = mpsc::sync_channel(1);
        let status = Arc::new(AtomicBool::new(false));
        let published = status.clone();
        let thread = thread::Builder::new()
            .name("rocks-api-node".into())
            .spawn(move || match RunningNode::start_embedded(config).map_err(convert) {
                Ok(node) => {
                    if ready
                        .send(Ok(mako_runtime::node::Handle::from(&node)))
                        .is_ok()
                    {
                        loop {
                            published.store(
                                node.ready()
                                    && node.store.log.replica_status(node.store.owner).leader,
                                Ordering::Release,
                            );
                            match stopped.recv_timeout(Duration::from_millis(20)) {
                                Err(mpsc::RecvTimeoutError::Timeout) => (),
                                _ => break,
                            }
                        }
                    }
                    published.store(false, Ordering::Release);
                    drop(node);
                }
                Err(error) => {
                    let _ = ready.send(Err(error));
                }
            })
            .map_err(io_error)?;
        let owner = Self {
            ready: status,
            stop,
            thread: Some(thread),
        };
        let node = wait
            .recv()
            .map_err(|_| Error::new(ErrorKind::IOError, "node owner failed to initialize"))??;
        Ok((owner, node))
    }
}
impl Drop for NodeOwner {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
struct Native(Arc<Shared>);
impl Drop for Native {
    fn drop(&mut self) {
        // The last backend handle must wait here. A timed-out worker owns
        // Shared itself, so waiting in Shared::drop could mean joining itself.
        let reads = std::mem::take(&mut *self.0.timed_out_reads.lock().expect("read cleanup"));
        for read in reads {
            let _ = read.join();
        }
    }
}
impl Backend for Native {
    fn set_promotion_limits(&self, limits: PromotionLimits) -> Result<()> {
        if matches!(self.0.owner, Owner::Group(_)) {
            return Err(Error::unsupported(
                "use the group owner to set shared promotion limits",
            ));
        }
        self.0.node.set_promotion_limits(limits).map_err(convert)
    }

    fn set_checkpoint_bytes(&self, limit: u64, opening: bool) -> Result<()> {
        if opening {
            self.0.node.checkpoint_bytes_on_open(limit).map_err(convert)
        } else {
            self.0.node.set_checkpoint_bytes(limit).map_err(convert)
        }
    }
    fn session_limits(&self) -> Result<SessionLimits> {
        self.0
            .node
            .store
            .log
            .sessions()
            .ok_or_else(|| Error::unsupported("numbered sessions require one database"))?
            .limits()
            .map_err(convert)
    }
    fn set_session_limits(&self, limits: SessionLimits) -> Result<()> {
        self.0
            .node
            .store
            .log
            .sessions()
            .ok_or_else(|| Error::unsupported("numbered sessions require one database"))?
            .configure(limits)
            .map_err(convert)
    }
    fn replica_status(&self) -> Result<ReplicaStatus> {
        let Some(status) = self.0.node.raft_status() else {
            let observed = self.0.node.store.replica_status();
            return Ok(ReplicaStatus {
                term: observed.term,
                healthy: observed.healthy,
                serving: observed.healthy && observed.leader && self.0.node.store.log.ready(),
                stalled: observed.stalled,
                ..ReplicaStatus::default()
            });
        };
        // This is also the final observation of a timed membership change.
        // Use the same recovery conditions as Log::ready without reacquiring
        // its application gate after the proposal has completed.
        let healthy = status.healthy();
        Ok(ReplicaStatus {
            group_id: Some(status.group),
            replica_id: Some(status.node),
            leader_id: status.leader,
            term: status.term,
            healthy,
            contact_age_ms: status.contact_age_ms,
            awaiting_snapshot: status.awaiting_snapshot,
            serving: healthy
                && status.is_leader
                && status.leader.is_some()
                && status.applied.index > 0
                && status.applied.term == status.term,
            #[cfg(feature = "native-fixtures")]
            last_log_index: status.raft_last_index.unwrap_or(status.committed.index),
            committed_index: status.committed.index,
            applied_index: status.applied.index,
            membership_index: status.membership.index,
            membership_confirmed: status.membership_confirmed,
            membership_confirmation_index: status.membership_confirmation_index,
            voters: status.membership.voters.iter().map(|p| p.id).collect(),
            learners: status.membership.learners.iter().map(|p| p.id).collect(),
            peers: status.membership.voters.iter().chain(&status.membership.learners)
                .map(|p| ReplicaPeer {
                    id: p.id, raft_address: p.address.clone(), transaction_address: p.endpoint.clone(),
                }).collect(),
            learner_status: status.learners.into_iter().map(Into::into).collect(),
            promotion: Some(status.promotion.into()),
            removed: status.membership.removed,
            stalled: status.failure.or(status.stalled),
            peer_errors: status.peer_errors,
            checkpoint_index: status.checkpoint.index,
            checkpoint_bytes: status.log.checkpoint_bytes,
            hard_log_limit_bytes: status.log.hard_limit_bytes,
            retained_log_bytes: status.log.retained_bytes,
            applied_log_bytes: status.log.applied_bytes,
            checkpointing: status.log.checkpointing,
            checkpoint_error: status.log.checkpoint_error,
            receiving_snapshot_index: status.log.receiving_snapshot.map(|p| p.index),
            installed_snapshot_index: status.log.last_installed_snapshot.map(|p| p.index),
        })
    }
    fn check_authority(&self, timeout: Duration) -> Result<ReplicaStatus> {
        let term = self.0.node.check_authority(timeout).map_err(convert)?;
        let status = self.replica_status()?;
        if !status.serving || status.term != term {
            return Err(Error::new(ErrorKind::TryAgain, "replica authority changed"));
        }
        Ok(status)
    }
    fn change_membership(
        &self,
        term: u64,
        index: u64,
        change: MembershipChange,
        timeout: Duration,
    ) -> Result<ReplicaStatus> {
        use mako_runtime::replication::ReplicaChange;
        let deadline = Instant::now()
            .checked_add(timeout)
            .ok_or_else(|| Error::invalid("membership deadline overflow"))?;
        if matches!(self.0.owner, Owner::Group(_)) {
            return Err(Error::unsupported(
                "database handles cannot change shared Raft membership",
            ));
        }
        let change = match change {
            MembershipChange::AddPeer(mut peer) => {
                peer.normalize(&mut BTreeSet::new())?;
                ReplicaChange::AddLearner {
                    id: peer.id,
                    raft: peer.raft_address,
                    endpoint: peer.transaction_address,
                }
            }
            MembershipChange::AddLearner(id) => {
                let peer = self
                    .0
                    .replica_peers
                    .iter()
                    .find(|p| p.id == id)
                    .ok_or_else(|| {
                        Error::invalid("learner must be in the configured endpoint directory")
                    })?;
                ReplicaChange::AddLearner {
                    id,
                    raft: peer.raft_address.clone(),
                    endpoint: peer.transaction_address.clone(),
                }
            }
            MembershipChange::Promote(id) => ReplicaChange::Promote(id),
            MembershipChange::Remove(id) => ReplicaChange::Remove(id),
        };
        self.0
            .node
            .change_embedded_membership_until(term, index, change, deadline)
            .map_err(|e| {
                if e.code == w::ErrorCode::Unknown {
                    Error::new(ErrorKind::Incomplete, e.message)
                } else {
                    convert(e)
                }
            })?;
        self.replica_status()
    }
    fn property_int_value(&self, name: &str) -> Result<Option<u64>> {
        self.0
            .node
            .store
            .log
            .storage_property(name)
            .map_err(convert)
    }
    fn history(&self, change: Option<HistoryOptions>) -> Result<HistoryStatus> {
        self.0.node.store.log.history(change).map_err(convert)
    }
    fn pin_snapshot(&self, at: Option<MakoTimestamp>) -> Result<backend::PinnedSnapshot> {
        let store = &self.0.node.store;
        let lease = match at {
            Some(time) => store.read_snapshot_at(time),
            None => store.read_snapshot(),
        }
        .map_err(convert)?;
        Ok(backend::PinnedSnapshot::Native(lease))
    }

    fn ready(&self) -> bool {
        let status = self.0.node.store.replica_status();
        status.healthy && status.leader && match &self.0.owner {
            Owner::Standalone(owner) => owner.ready.load(std::sync::atomic::Ordering::Acquire),
            Owner::Group(group) => group.ready(),
        }
    }
    fn column_families(&self) -> Vec<(String, u64)> {
        self.0
            .config
            .tables
            .iter()
            .map(|t| (t.name.clone(), t.id))
            .collect()
    }
    fn validate_write(&self, _: &WriteOptions) -> Result<()> {
        Ok(())
    }
    fn sync_wal(&self) -> Result<()> {
        self.0.node.store.log.sync_wal().map_err(convert)
    }
    fn begin(&self) -> Result<Box<dyn Session>> {
        self.start_session(Mode::Transaction)
    }
    fn begin_read(&self, deadline: Instant) -> Result<Box<dyn Session>> {
        self.start_session(Mode::Read(deadline))
    }
    fn begin_snapshot(&self, pin: &backend::PinnedSnapshot) -> Result<Box<dyn Session>> {
        let backend::PinnedSnapshot::Native(lease) = pin else {
            return Err(Error::invalid("native reads require a runtime lease"));
        };
        self.start_session(Mode::Snapshot(lease.clone()))
    }
    fn resolve(&self, id: TransactionId) -> Result<Outcome> {
        if id.coordinator != self.0.config.owner
            || id.worker >= self.0.config.workers
            || id.incarnation == 0
            || id.attempt == 0
        {
            return Err(Error::invalid(
                "identity belongs to another coordinator or invalid stream",
            ));
        }
        let store = &self.0.node.store;
        let unresolved = |e: w::Error| {
            if matches!(
                e.code,
                w::ErrorCode::OldNumber | w::ErrorCode::SessionExpired | w::ErrorCode::SessionBusy
            ) {
                convert(e).with_transaction(id)
            } else {
                Error::new(ErrorKind::UnknownCommit, e.to_string()).with_transaction(id)
            }
        };
        // Stream numbers repeat across databases. An unknown identity from
        // another member must never reserve a coordinator lane here.
        if matches!(self.0.owner, Owner::Group(_)) {
            // A saved pending ID is already bound here. In particular, run
            // its expiry response through the normal lane release below.
            let saved_here = matches!(self.0.lanes.lock().expect("coordinator lanes").slots[id.worker as usize],
                Lane::Pending(saved) if saved == id);
            if !saved_here {
                // The token belongs to one session of one database.
                store.journal.lookup(id).map_err(unresolved)?;
            }
        }
        let previously_pending = {
            let mut lanes = self.0.lanes.lock().expect("coordinator lanes");
            let pending = match lanes.slots[id.worker as usize] {
                Lane::Free => false,
                Lane::Pending(saved) if saved == id => true,
                _ => {
                    return Err(Error::new(
                        ErrorKind::Busy,
                        "stream has a live or different pending transaction",
                    ))
                }
            };
            lanes.slots[id.worker as usize] = Lane::Resolving;
            pending
        };
        // A number that this handle has not used yet can still start. For any
        // other one the answer is final, even if it never reached the log.
        let network = self.0.node.network.clone();
        let result = if self.0.session.issued(id) {
            client::resolve_issued(network, store.clone(), id, TIMEOUT)
        } else {
            client::resolve_transaction(network, store.clone(), id, TIMEOUT)
        }
        .and_then(|outcome| {
            // A lost reply can also lose the per-call sync request. This is
            // the first confirmation of that commit. Keep the lane fenced
            // through the barrier, including on a retry after a sync error.
            if previously_pending && outcome == Outcome::Commit {
                store.log.sync_wal()?;
            }
            Ok(outcome)
        })
        .map_err(unresolved);
        // Asking about an unseen number is not evidence that this lane
        // has sent a commit. A real lost reply still fences its own lane.
        let pending = matches!(&result, Err(e) if e.kind() == ErrorKind::UnknownCommit)
            && (previously_pending
                || store.log.sessions().is_none()
                || !matches!(store.journal.lookup(id), Ok(None)));
        if result.is_ok() {
            self.0.session.acknowledge(id);
        } else if matches!(&result, Err(e) if e.kind() == ErrorKind::SessionExpired) {
            self.0.session.expired(id);
        }
        let next = if !pending {
            Lane::Free
        } else {
            Lane::Pending(id)
        };
        self.0.lanes.lock().expect("coordinator lanes").slots[id.worker as usize] = next;
        result
    }
}

#[derive(Clone)]
enum Mode {
    Transaction,
    Snapshot(Arc<mako_runtime::history::SnapshotLease>),
    Read(Instant),
}

impl Mode {
    fn expired(&self) -> bool {
        matches!(self, Self::Read(end) if Instant::now() >= *end)
    }

    fn wait<T>(&self, replies: Receiver<T>) -> Option<T> {
        match self {
            Self::Read(end) => replies
                .recv_timeout(end.saturating_duration_since(Instant::now()))
                .ok(),
            _ => replies.recv().ok(),
        }
    }

    fn convert(&self, error: w::Error) -> Error {
        if matches!(self, Self::Read(_))
            && matches!(
                error.code,
                w::ErrorCode::Transport
                    | w::ErrorCode::Closed
                    | w::ErrorCode::RouteChanged
                    | w::ErrorCode::Unknown
                    | w::ErrorCode::CommittedFailure
            )
        {
            return Error::read_interrupted();
        }
        convert(error)
    }
}

impl Native {
    fn start_session(&self, mode: Mode) -> Result<Box<dyn Session>> {
        let index = self.0.start_lane(&mode)?;
        let (send, receive) = mpsc::sync_channel(1);
        let (ready, wait) = mpsc::sync_channel(1);
        let shared = self.0.clone();
        let attempt = mode.clone();
        let thread = match thread::Builder::new()
            .name(index.map_or_else(|| "rocks-api-read".into(), |i| format!("rocks-api-{i}")))
            .spawn(move || lane(shared, index, receive, ready, attempt))
        {
            Ok(thread) => thread,
            Err(error) => {
                let mut lanes = self.0.lanes.lock().expect("coordinator lanes");
                match index {
                    Some(i) => lanes.slots[i] = Lane::Free,
                    None => lanes.waiting -= 1,
                }
                return Err(io_error(error));
            }
        };
        match mode.wait(wait) {
            Some(Ok((id, authority))) => Ok(Box::new(NativeSession {
                shared: self.0.clone(),
                index: id.worker as usize,
                id,
                authority,
                mode,
                send,
                thread: Some(thread),
            })),
            None if matches!(mode, Mode::Read(_)) => {
                self.0.finish_read_later(thread);
                Err(Error::read_interrupted())
            }
            failure => {
                drop(send);
                let _ = thread.join();
                Err(failure.and_then(Result::err).unwrap_or_else(|| {
                    Error::new(ErrorKind::IOError, "coordinator failed to initialize")
                }))
            }
        }
    }
}

enum Command {
    Get(u64, Vec<u8>),
    Put(u64, Vec<u8>, Vec<u8>),
    Delete(u64, Vec<u8>),
    Scan(u64, Bound, Bound, bool, usize),
    ScanPage(u64, Bound, Bound, bool),
    Commit {
        #[cfg(test)]
        drop_reply: bool,
    },
    Abort,
}
enum Response {
    Unit,
    Value(Option<Vec<u8>>),
    Rows(Vec<Row>),
}
type Work = (Command, SyncSender<Result<Response>>);
struct NativeSession {
    shared: Arc<Shared>,
    index: usize,
    id: TransactionId,
    authority: Option<u64>,
    mode: Mode,
    send: SyncSender<Work>,
    thread: Option<JoinHandle<()>>,
}
impl NativeSession {
    fn call(&self, command: Command) -> Result<Response> {
        let (send, receive) = mpsc::sync_channel(1);
        if self.mode.expired() {
            return Err(Error::read_interrupted());
        }
        self.send
            .send((command, send))
            .map_err(|_| self.disconnected())?;
        self.mode.wait(receive).ok_or_else(|| self.disconnected())?
    }
    fn disconnected(&self) -> Error {
        if matches!(self.mode, Mode::Read(_)) {
            return Error::read_interrupted();
        }
        Error::new(
            ErrorKind::UnknownCommit,
            "coordinator lane stopped; resolve the saved identity",
        )
        .with_transaction(self.id)
    }
    fn finish(&mut self, command: Command, sync: bool) -> Result<()> {
        // The completed transaction is in the ordered journal. Share one
        // barrier with overlapping callers before freeing its session lane.
        let result = self.call(command).and_then(|_| {
            #[cfg(all(test, feature = "native-fixtures"))]
            if let Some(pause) = BEFORE_SYNC.take() {
                assert!(sync);
                pause();
            }
            if sync {
                self.shared.node.store.log.sync_wal().map_err(|error| {
                    Error::new(ErrorKind::UnknownCommit, error.to_string())
                        .with_transaction(self.id)
                })?;
            }
            Ok(())
        });
        if let Some(thread) = self.thread.take() {
            // On a timeout, dropping the sender asks the worker to abort.
            // It owns the read slot through cleanup, even after we return.
            if self.mode.expired() {
                self.shared.finish_read_later(thread);
                return Err(Error::read_interrupted());
            }
            if thread.join().is_err() {
                if !matches!(self.mode, Mode::Read(_)) {
                    self.shared.lanes.lock().expect("coordinator lanes").slots[self.index] =
                        Lane::Pending(self.id);
                }
                return Err(self.disconnected());
            }
        }
        if matches!(self.mode, Mode::Read(_)) {
            return result;
        }
        // Release only after the caller received the terminal result and joined
        // the owner. A lost reply must never create a stream reuse window.
        let next = if matches!(&result, Err(e) if e.kind() == ErrorKind::UnknownCommit) {
            Lane::Pending(self.id)
        } else {
            self.shared.session.acknowledge(self.id);
            Lane::Free
        };
        self.shared.lanes.lock().expect("coordinator lanes").slots[self.index] = next;
        result
    }
}
impl Session for NativeSession {
    fn authority(&self) -> Option<u64> {
        self.authority
    }
    fn bind_snapshot(&mut self, pin: &backend::PinnedSnapshot) -> Result<()> {
        let backend::PinnedSnapshot::Native(lease) = pin else {
            return Err(Error::invalid("native reads require a runtime lease"));
        };
        if matches!(&self.mode, Mode::Snapshot(bound) if Arc::ptr_eq(bound, lease)) {
            Ok(())
        } else {
            Err(Error::invalid("session started with a different lease"))
        }
    }

    fn scan_page(
        &mut self,
        table: u64,
        lower: Bound,
        upper: Bound,
        reverse: bool,
    ) -> Result<Vec<Row>> {
        match self.call(Command::ScanPage(table, lower, upper, reverse))? {
            Response::Rows(rows) => Ok(rows),
            _ => unreachable!(),
        }
    }
    fn id(&self) -> TransactionId {
        self.id
    }
    fn get(&mut self, table: u64, key: &[u8]) -> Result<Option<Vec<u8>>> {
        match self.call(Command::Get(table, key.to_vec()))? {
            Response::Value(v) => Ok(v),
            _ => unreachable!(),
        }
    }
    fn put(&mut self, table: u64, key: &[u8], value: &[u8]) -> Result<()> {
        self.call(Command::Put(table, key.to_vec(), value.to_vec()))
            .map(|_| ())
    }
    fn delete(&mut self, table: u64, key: &[u8]) -> Result<()> {
        self.call(Command::Delete(table, key.to_vec())).map(|_| ())
    }
    fn scan(
        &mut self,
        table: u64,
        lower: Bound,
        upper: Bound,
        reverse: bool,
        limit: usize,
    ) -> Result<Vec<Row>> {
        match self.call(Command::Scan(table, lower, upper, reverse, limit))? {
            Response::Rows(v) => Ok(v),
            _ => unreachable!(),
        }
    }
    fn commit(self: Box<Self>) -> Result<()> {
        self.commit_with_sync(false)
    }
    fn commit_with_sync(mut self: Box<Self>, sync: bool) -> Result<()> {
        self.finish(Command::Commit {
            #[cfg(test)]
            drop_reply: DROP_COMMIT_REPLY.replace(false),
        }, sync)
    }
    fn rollback(mut self: Box<Self>) -> Result<()> {
        self.finish(Command::Abort, false)
    }
}
impl Drop for NativeSession {
    fn drop(&mut self) {
        if self.thread.is_some() {
            let _ = self.finish(Command::Abort, false);
        }
    }
}

fn lane(
    shared: Arc<Shared>,
    index: Option<usize>,
    receive: Receiver<Work>,
    ready: SyncSender<Result<(TransactionId, Option<u64>)>>,
    mode: Mode,
) {
    let plain = matches!(mode, Mode::Read(_));
    let index = match index {
        Some(index) => index,
        None => match shared.claim_lane(&mode) {
            Ok(index) => index,
            Err(error) => {
                let _ = ready.send(Err(error));
                return;
            }
        },
    };
    let setup = (|| {
        let mut client = Client::new(
            shared.node.network.clone(),
            shared.config.peers.clone(),
            w::Stream {
                node: shared.config.owner,
                worker: index as u32,
            },
            0,
            TIMEOUT,
        )?;
        client = if plain {
            client.with_session(shared.session.clone())
        } else {
            client.with_handoff(shared.session.clone())
        };
        for (owner, replicas) in &shared.config.replica_groups {
            client.set_replicas(*owner, replicas.clone())?;
        }
        let worker = shared
            .node
            .store
            .database
            .worker()
            .map_err(storage::engine)?;
        Ok::<_, w::Error>((client, worker))
    })();
    let (mut client, mut worker) = match setup {
        Ok(value) => value,
        Err(error) => {
            shared.lanes.lock().expect("coordinator lanes").slots[index] = Lane::Free;
            let _ = ready.send(Err(mode.convert(error)));
            return;
        }
    };
    let (result, reply) = serve(
        &shared,
        index,
        &mut client,
        &mut worker,
        receive,
        &ready,
        &mode,
    );
    let id = client.last_attempt_id();
    let fenced = client.is_fenced();
    {
        let mut lanes = shared.lanes.lock().expect("coordinator lanes");
        let started = matches!(lanes.slots[index], Lane::Active);
        lanes.slots[index] = if plain {
            // The caller may already have timed out. No result handoff is
            // needed, but an unconfirmed cleanup must fence this stream.
            if fenced {
                Lane::ReadFenced
            } else {
                Lane::Free
            }
        } else if fenced || (started && reply.is_none()) {
            Lane::Pending(id)
        } else if started {
            Lane::Active
        } else {
            Lane::Free
        };
    }
    let result = result.map_err(|error| {
        if fenced && !plain {
            Error::new(ErrorKind::UnknownCommit, error.to_string()).with_transaction(id)
        } else {
            mode.convert(error)
        }
    });
    if let Some(reply) = reply {
        let _ = reply.send(result.map(|()| Response::Unit));
    } else if let Err(error) = result {
        let _ = ready.send(Err(error));
    }
}
fn serve(
    shared: &Shared,
    index: usize,
    client: &mut Client,
    worker: &mut mako_storage_api::Worker,
    receive: Receiver<Work>,
    ready: &SyncSender<Result<(TransactionId, Option<u64>)>>,
    mode: &Mode,
) -> (w::Result<()>, Option<SyncSender<Result<Response>>>) {
    let attempt = match mode {
        Mode::Snapshot(pin) => {
            client.begin_snapshot(shared.node.store.clone(), worker, pin.clone())
        }
        Mode::Transaction => client.begin(shared.node.store.clone(), worker),
        Mode::Read(end) => client.begin_read_until(shared.node.store.clone(), worker, *end),
    };
    let mut tx = match attempt {
        Ok(tx) => tx,
        Err(e) => return (Err(e), None),
    };
    shared.lanes.lock().expect("coordinator lanes").slots[index] = Lane::Active;
    if ready.send(Ok((tx.id(), tx.authority()))).is_err() {
        return (tx.abort(), None);
    }
    while let Ok((command, reply)) = receive.recv() {
        let scanning = matches!(&command, Command::Scan(..) | Command::ScanPage(..));
        let table = |table| w::TableKey {
            table,
            warehouse: 0,
        };
        let result = match command {
            Command::Get(t, k) => tx
                .get_routed(&shared.node.schema, table(t), &k)
                .map(Response::Value),
            Command::Put(t, k, v) => tx
                .mutate_routed(&shared.node.schema, table(t), w::Mutation::Put, &k, &v)
                .map(|()| Response::Unit),
            Command::Delete(t, k) => {
                tx.get_routed(&shared.node.schema, table(t), &k)
                    .and_then(|value| {
                        // Native Remove has an existence precondition. RocksDB Delete
                        // also succeeds for absence; retain that absence dependency.
                        if value.is_some() {
                            tx.mutate_routed(
                                &shared.node.schema,
                                table(t),
                                w::Mutation::Remove,
                                &k,
                                b"",
                            )?;
                        }
                        Ok(Response::Unit)
                    })
            }
            Command::ScanPage(t, l, u, r) => tx
                .scan_routed_page(&shared.node.schema, table(t), l, u, r)
                .map(Response::Rows),
            Command::Scan(t, l, u, r, n) => tx
                .scan_routed(&shared.node.schema, table(t), l, u, r, n)
                .map(Response::Rows),
            Command::Commit {
                #[cfg(test)]
                drop_reply,
            } => {
                let result = tx.commit();
                #[cfg(test)]
                if result.is_ok() && drop_reply {
                    return (result, None);
                }
                return (result, Some(reply));
            }
            Command::Abort => return (tx.abort(), Some(reply)),
        }
        .map_err(|error| {
            if matches!(mode, Mode::Read(_)) {
                return mode.convert(error);
            }
            let error = if scanning && error.code == w::ErrorCode::Capacity {
                Error::new(ErrorKind::Incomplete, error.to_string())
            } else {
                convert(error)
            };
            error.with_transaction(tx.id())
        });
        let _ = reply.send(result);
    }
    (tx.abort(), None)
}

pub(super) fn convert(error: w::Error) -> Error {
    let kind = match error.code {
        w::ErrorCode::Conflict | w::ErrorCode::Busy => ErrorKind::Busy,
        w::ErrorCode::RouteChanged => ErrorKind::TryAgain,
        w::ErrorCode::SnapshotTooOld => ErrorKind::SnapshotTooOld,
        w::ErrorCode::Invalid | w::ErrorCode::Capacity => ErrorKind::InvalidArgument,
        w::ErrorCode::Unknown | w::ErrorCode::CommittedFailure => ErrorKind::UnknownCommit,
        w::ErrorCode::Corruption => return Error::new(ErrorKind::Corruption, error.message),
        w::ErrorCode::OldNumber => ErrorKind::OldNumber,
        w::ErrorCode::SessionExpired => ErrorKind::SessionExpired,
        w::ErrorCode::SessionBusy => ErrorKind::SessionBusy,
        _ => ErrorKind::IOError,
    };
    Error::new(kind, error.to_string())
}
fn io_error(error: std::io::Error) -> Error {
    Error::new(ErrorKind::IOError, error.to_string())
}

fn has_entry(
    mut entries: impl Iterator<Item = std::io::Result<std::fs::DirEntry>>,
) -> Result<bool> {
    Ok(entries.next().transpose().map_err(io_error)?.is_some())
}

fn file_exists(path: &Path) -> Result<bool> {
    match std::fs::metadata(path) {
        Ok(meta) => Ok(meta.is_file()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(io_error(e)),
    }
}

#[cfg(test)]
thread_local! {
    // Carry the caller's fault on its command so a concurrent test cannot
    // accidentally consume another transaction's lost reply.
    static DROP_COMMIT_REPLY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    #[cfg(feature = "native-fixtures")]
    static BEFORE_SYNC: std::cell::Cell<Option<Box<dyn FnOnce()>>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn failed_directory_iteration_is_an_io_error() {
        let entries = std::iter::once(Err(std::io::Error::other("directory read failed")));
        let error = has_entry(entries).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::IOError);
        assert!(error.to_string().contains("directory read failed"));
    }

    #[test]
    fn membership_deadline_covers_health_and_final_status_during_a_disk_stall() {
        let root = std::env::temp_dir().join(format!("rocks-membership-{}", std::process::id()));
        let peers: Vec<_> = (1..=2)
            .map(|id| ReplicaPeer {
                id,
                raft_address: mako_test_ports::address(),
                transaction_address: mako_test_ports::address(),
            })
            .collect();
        let mut options = Options::default();
        options.set_max_transactions(1);
        options
            .set_replication(ReplicationOptions {
                group_id: 87003,
                replica_id: 1,
                initial_voters: vec![1],
                peers: peers.clone(),
            })
            .unwrap();
        let mut config = DB::raw_config(
            &options,
            &root.join("data"),
            root.join("node"),
            true,
            [DEFAULT_COLUMN_FAMILY_NAME],
        )
        .unwrap();
        config.listen = peers[0].transaction_address.clone();
        config.replica_groups.insert(
            0,
            w::ReplicaSet {
                group: 87003,
                endpoints: peers
                    .iter()
                    .map(|p| p.transaction_address.clone())
                    .collect(),
            },
        );
        let (owner, node) = NodeOwner::start(config.clone()).unwrap();
        let db = Arc::new(Native::new(Owner::Standalone(owner), node, config, peers));
        let deadline = Instant::now() + TIMEOUT;
        while !db.ready() {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(10));
        }
        let initial = db.check_authority(TIMEOUT).unwrap();
        let added = db
            .change_membership(
                initial.term,
                initial.membership_index,
                MembershipChange::AddLearner(2),
                TIMEOUT,
            )
            .unwrap();
        // A publication holds the same gate as a checkpoint doing disk I/O.
        // Observe both the admission path and the exact status path used on
        // successful return, keeping the gate closed until both have replied.
        let id = TransactionId {
            coordinator: 0,
            worker: 0,
            incarnation: 1,
            attempt: 1,
            token: [0; 2],
        };
        let (send, recv) = mpsc::channel();
        let mut replies = Vec::new();
        let public = DB::from_backend(db.clone()).unwrap();
        thread::scope(|scope| {
            db.0.node
                .store
                .log
                .publish(id, &mut || {
                    scope.spawn(|| {
                        let err = db
                            .change_membership(
                                added.term,
                                added.membership_index,
                                MembershipChange::Promote(2),
                                Duration::from_millis(100),
                            )
                            .unwrap_err();
                        assert_eq!(err.kind(), ErrorKind::Busy, "{err}");
                        assert!(err.to_string().contains("offline=true"), "{err}");
                        send.send("admission").unwrap();
                    });
                    scope.spawn(|| {
                        assert!(db.replica_status().unwrap().serving);
                        send.send("status").unwrap();
                    });
                    scope.spawn(|| {
                        let mut watch = public.watch_replica().unwrap();
                        assert!(watch.current().serving);
                        watch.wait_for_change(Duration::from_millis(100)).unwrap();
                        send.send("watch").unwrap();
                    });
                    while replies.len() < 3 {
                        let Ok(reply) = recv.recv_timeout(Duration::from_secs(1)) else {
                            break;
                        };
                        replies.push(reply);
                    }
                    // Unlike the offline promotion, removal can be proposed.
                    // Hold application past its deadline, then verify the
                    // change takes effect without submitting it again.
                    scope.spawn(|| {
                        let err = public
                            .change_membership(
                                added.term,
                                added.membership_index,
                                MembershipChange::Remove(2),
                                Duration::from_millis(250),
                            )
                            .unwrap_err();
                        assert_eq!(err.kind(), ErrorKind::Incomplete, "{err}");
                        send.send("removal").unwrap();
                    });
                    assert_eq!(
                        recv.recv_timeout(Duration::from_secs(1)).unwrap(),
                        "removal"
                    );
                    Ok(())
                })
                .unwrap();
        });
        let removed = public.check_authority(TIMEOUT).unwrap();
        assert!(removed.membership_index > added.membership_index);
        assert_eq!(removed.removed, [2]);
        drop((public, db));
        std::fs::remove_dir_all(root).unwrap();
        replies.sort();
        assert_eq!(replies, ["admission", "status", "watch"]);
    }

    #[test]
    fn storage_corruption_survives_the_runtime_boundary() {
        let error = storage::engine(mako_storage_api::Error {
            kind: mako_storage_api::ErrorKind::Corruption,
            message: "damaged block".into(),
        });
        assert_eq!(convert(error).kind(), ErrorKind::Corruption);
        let error = storage::engine(mako_storage_api::Error {
            kind: mako_storage_api::ErrorKind::Fatal,
            message: "ordinary I/O failure".into(),
        });
        assert_eq!(convert(error).kind(), ErrorKind::IOError);
    }
    #[test]
    fn lost_commit_reply_fences_stream_and_resolves_saved_decision() {
        let root =
            std::env::temp_dir().join(format!("rocks-api-lost-reply-{}", std::process::id()));
        let mut options = Options::default();
        options.create_if_missing(true);
        options.set_max_transactions(1);
        let db = DB::open(&options, &root).unwrap();
        let tx = db.transaction();
        tx.put(b"committed", b"once").unwrap();
        let id = tx.transaction_id().unwrap();
        DROP_COMMIT_REPLY.set(true);
        let error = tx.commit().unwrap_err();
        assert_eq!(error.kind(), ErrorKind::UnknownCommit);
        assert_eq!(error.transaction_id(), Some(id));
        assert_eq!(db.pending_transactions(), [id]);
        assert_eq!(db.get(b"committed").unwrap_err().kind(), ErrorKind::Busy);
        assert_eq!(db.resolve(id).unwrap(), Outcome::Commit);
        assert!(db.pending_transactions().is_empty());
        // Resolution alone has no extra acknowledgement round trip.
        assert_eq!(db.resolve(id).unwrap(), Outcome::Commit);
        assert_eq!(db.get(b"committed").unwrap(), Some(b"once".to_vec()));
        assert_eq!(db.resolve(id).unwrap_err().kind(), ErrorKind::OldNumber);
        let tx = db.transaction();
        tx.put(b"second", b"recover").unwrap();
        let pending = tx.transaction_id().unwrap();
        DROP_COMMIT_REPLY.set(true);
        assert_eq!(tx.commit().unwrap_err().kind(), ErrorKind::UnknownCommit);
        drop(db);
        let db = DB::open(&Options::default(), &root).unwrap();
        assert_eq!(db.resolve(id).unwrap_err().kind(), ErrorKind::OldNumber);
        assert_eq!(db.resolve(pending).unwrap(), Outcome::Commit);
        assert_eq!(db.get(b"second").unwrap(), Some(b"recover".to_vec()));
        let mut write = WriteOptions::default();
        write.set_sync(true);
        let tx = db.transaction_opt(&write, &Default::default());
        tx.put(b"forced", b"lost").unwrap();
        let forced = tx.transaction_id().unwrap();
        DROP_COMMIT_REPLY.set(true);
        assert_eq!(tx.commit().unwrap_err().kind(), ErrorKind::UnknownCommit);
        assert_eq!(db.pending_transactions(), [forced]);
        assert_eq!(db.resolve(forced).unwrap(), Outcome::Commit);
        assert!(db.pending_transactions().is_empty());
        assert_eq!(db.get(b"forced").unwrap(), Some(b"lost".to_vec()));
        drop(db);
        // Share the single fault hook with the other lost replies above.
        // Group lookups normally preflight the registration before taking a
        // lane. This pending transaction still needs to release its lane if
        // the result has expired by the time the caller asks.
        let mut options = GroupOptions::new(root.join("group"));
        options.create = true;
        let mut app = ApplicationOptions::new(11);
        app.max_transactions = 1;
        let mut parallel = ApplicationOptions::new(22);
        parallel.max_transactions = 2;
        let group = DatabaseGroup::open(options, vec![app, parallel]).unwrap();
        let db = group.database(11).unwrap();
        let tx = db.transaction();
        tx.put(b"lost", b"applied").unwrap();
        let id = tx.transaction_id().unwrap();
        DROP_COMMIT_REPLY.set(true);
        assert_eq!(tx.commit().unwrap_err().kind(), ErrorKind::UnknownCommit);
        assert_eq!(db.pending_transactions(), [id]);
        db.set_session_limits(SessionLimits {
            idle_ms: 1,
            ..SessionLimits::default()
        })
        .unwrap();
        thread::sleep(Duration::from_millis(20));
        assert_eq!(
            db.resolve(id).unwrap_err().kind(),
            ErrorKind::SessionExpired
        );
        assert!(db.pending_transactions().is_empty());
        db.set_session_limits(SessionLimits::default()).unwrap();
        assert_eq!(db.get(b"lost").unwrap(), Some(b"applied".to_vec()));
        drop(db);
        unacknowledged_reply_bounds_the_other_worker(&group);
        drop(group);
        std::fs::remove_dir_all(root).unwrap();
    }

    fn unacknowledged_reply_bounds_the_other_worker(group: &DatabaseGroup) {
        let db = group.database(22).unwrap();
        let tx = db.transaction();
        tx.put(b"uncertain", b"once").unwrap();
        let missing = tx.transaction_id().unwrap();
        assert_eq!(missing.attempt, 1);
        DROP_COMMIT_REPLY.set(true);
        assert_eq!(tx.commit().unwrap_err().kind(), ErrorKind::UnknownCommit);

        let mut ids = vec![missing];
        for n in 2..=128u64 {
            let tx = db.transaction();
            tx.put(b"overwrites", n.to_be_bytes()).unwrap();
            let id = tx.transaction_id().unwrap();
            assert_eq!((id.incarnation, id.attempt), (missing.incarnation, n));
            assert_ne!(id.worker, missing.worker);
            tx.commit().unwrap();
            ids.push(id);
            if n == 64 {
                group.checkpoint().unwrap();
            }
        }
        assert_eq!(db.pending_transactions(), [missing]);
        assert_eq!(
            db.put(b"full", b"blocked").unwrap_err().kind(),
            ErrorKind::SessionBusy
        );
        assert_eq!(db.resolve(ids[127]).unwrap(), Outcome::Commit);
        assert_eq!(db.resolve(missing).unwrap(), Outcome::Commit);
        assert!(db.pending_transactions().is_empty());
        let tx = db.transaction();
        tx.put(b"after", b"known").unwrap();
        assert_eq!(tx.transaction_id().unwrap().attempt, 129);
        tx.commit().unwrap();
        for id in ids {
            assert_eq!(db.resolve(id).unwrap_err().kind(), ErrorKind::OldNumber);
        }
        assert_eq!(db.get(b"uncertain").unwrap(), Some(b"once".to_vec()));
        assert_eq!(db.get(b"full").unwrap(), None);
    }
}
