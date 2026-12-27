//! Affine coordinator lanes. Only owned commands and results cross threads.
use crate::{
    Backend, Bound, ConnectionLease, Error, ErrorKind, Outcome, ReadView, Result, Row, Session, SqlScope,
    SqlScopes, SqlWriteModes, TransactionId, WriteAdmission, WriteMode,
};
mod catalogs;
mod aliases;
mod alias_completion;
mod readers;
mod replication;
mod workers;
use crate::{MembershipChange, ReplicaPeer, ReplicaStatus};
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub mod successor_pause;
pub use mako_runtime::node::Config;
use mako_runtime::{
    client::{self, Client},
    migration::{Kind, TableAccess},
    node::RunningNode,
    storage, wire as w,
};
use readers::{NativeConnection, NativeReadView, ReadMaintenance};
use std::{
    sync::{
        mpsc::{self, Receiver, SyncSender},
        Arc, Mutex, Weak,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const TIMEOUT: Duration = Duration::from_secs(10);

impl RuntimeBackend {
    /// Drive registered readers at a controlled scheduling deadline. This does
    /// not alter server leases or the foreground request timeout.
    #[cfg(feature = "test-hooks")]
    #[doc(hidden)]
    pub fn test_maintain_readers(&self, deadline: Instant) -> Vec<Result<()>> {
        self.readers.test_maintain(deadline)
    }

    /// Native store property, when supported by the configured engine.
    pub fn property_int_value(&self, name: &str) -> Result<Option<u64>> {
        self.shared.node.store.log.storage_property(name).map_err(convert)
    }
    /// Capture a relaxed HLC boundary and routing generation for raw KV reads.
    pub fn read_snapshot(&self) -> Result<w::ReadSnapshot> {
        self.shared.node.store.read_snapshot().map_err(convert)
    }
    /// Observe pin release in controlled failure histories; never compiled into
    /// normal builds. Cutting this domain does not change routing or authority.
    #[cfg(feature = "test-hooks")]
    #[doc(hidden)]
    pub fn test_epoch_domain(&self) -> Arc<mako_runtime::epoch::EpochDomain> {
        self.shared.node.store.epochs.clone()
    }

    /// Observe a saved transaction at a controlled crash boundary. Never
    /// compiled into production; this does not drive recovery or change state.
    #[cfg(feature = "test-hooks")]
    #[doc(hidden)]
    pub fn test_transaction_entry(
        &self,
        id: TransactionId,
    ) -> Result<Option<sto_core::protocol::journal::Entry>> {
        self.shared.node.store.journal.lookup(id).map_err(convert)
    }
    /// Start one durable raw-KV shard. The configured tables need not include a
    /// RocksDB default column family. This returns after listener startup; use
    /// wait_ready after starting the other configured shards.
    pub fn open_config(config: Config) -> Result<Self> {
        Self::open_config_checked(config, |_| Ok(()))
    }

    /// Resolve manager configuration and validate it before opening storage or
    /// listeners. A facade can reject its own schema requirements in check.
    pub fn open_config_checked(
        config: Config,
        check: impl FnOnce(&Config) -> Result<()>,
    ) -> Result<Self> {
        Self::open_config_checked_with_peers(config, Vec::new(), check)
    }

    /// Install the permanent replica directory before starting listeners. A
    /// nonempty directory must match this node's listeners, bootstrap voters
    /// and owner routing. An empty directory retains open_config behavior.
    pub fn open_config_checked_with_peers(
        mut config: Config,
        replica_peers: Vec<ReplicaPeer>,
        check: impl FnOnce(&Config) -> Result<()>,
    ) -> Result<Self> {
        replication::validate_directory(&config, &replica_peers)?;
        mako_runtime::manager::configure(&mut config).map_err(convert)?;
        config.schema().map_err(convert)?;
        if config.volatile
            || config
                .tables
                .iter()
                .any(|t| t.warehouse || t.name.contains('\0') || t.kind == Kind::Replicated)
            || config.persistence.as_ref().is_some_and(|c| !c.sync_writes)
            || config.replication.as_ref().is_some_and(|c| !c.sync_writes)
            || (0..config.nodes).any(|owner| {
                owner != config.owner
                    && !config.peers.contains_key(&owner)
                    && !config.replica_groups.contains_key(&owner)
            })
        {
            return Err(Error::invalid("KV API requires durable synchronous logging, raw tables, and complete peer routing"));
        }
        check(&config)?;
        let (owner, node) = NodeOwner::start(config.clone())?;
        let lanes = vec![Lane::Free; config.workers as usize];
        let shared = Arc::new(Shared {
            workers: workers::Workers::new(lanes.len()),
            node,
            _owner: owner,
            config,
            lanes: Mutex::new(lanes),
            recovered_term: Mutex::new(None),
            replica_peers,
        });
        let cleanup = Arc::new(Cleanup::start(Arc::downgrade(&shared))?);
        let readers = ReadMaintenance::start()?;
        Ok(Self {
            shared,
            _cleanup: cleanup,
            readers,
        })
    }

    /// Configured raw table names and IDs, shared by every attached API handle.
    pub fn tables(&self) -> impl Iterator<Item = (&str, u64)> + '_ {
        self.shared
            .config
            .tables
            .iter()
            .filter(|t| t.access == TableAccess::Raw)
            .map(|t| (t.name.as_str(), t.id))
    }

    /// Wait for recovered coordinator authority without replaying any body.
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
}

#[derive(Clone, Copy)]
enum Lane {
    Free,
    Starting,
    Active,
    // The body ended, but its caller has not received native cleanup completion.
    Finishing(TransactionId),
    Pending(TransactionId),
    Resolving,
}
struct Shared {
    // Close and join idle workers before dropping the native runtime owner.
    workers: workers::Workers,
    node: mako_runtime::node::Handle,
    _owner: NodeOwner,
    config: Config,
    lanes: Mutex<Vec<Lane>>,
    recovered_term: Mutex<Option<u64>>,
    replica_peers: Vec<ReplicaPeer>,
}
impl Shared {
    fn resolve_claimed(&self, id: TransactionId) -> Result<Outcome> {
        let guard = Resolution {
            shared: self,
            id,
            finished: false,
        };
        let result = client::resolve_transaction(
            self.node.network.clone(),
            self.node.store.clone(),
            id,
            TIMEOUT,
        )
        .map_err(|e| Error::new(ErrorKind::UnknownCommit, e.to_string()).with_transaction(id));
        guard.finish(result)
    }
    fn reserve_recovered_streams(&self) -> Result<()> {
        let status = self.node.store.log.replica_status(self.config.owner);
        if !status.leader {
            return Err(Error::new(
                ErrorKind::TryAgain,
                "replica is not coordinator authority",
            ));
        }
        let mut recovered = self
            .recovered_term
            .lock()
            .expect("coordinator recovery term");
        if *recovered == Some(status.term) {
            return Ok(());
        }
        // Defer the authoritative journal read until this replica has authority.
        // Opening followers must not depend on a quorum already being present.
        let entries = self.node.store.journal.entries().map_err(convert)?;
        let mut lanes = self.lanes.lock().expect("coordinator lanes");
        for entry in entries {
            if entry.unresolved() && entry.transaction.id.coordinator == self.config.owner {
                let id = entry.transaction.id;
                let lane = lanes
                    .get_mut(id.worker as usize)
                    .ok_or_else(|| Error::invalid("recovered stream exceeds configured workers"))?;
                if matches!(lane, Lane::Free) {
                    *lane = Lane::Pending(id);
                }
            }
        }
        *recovered = Some(status.term);
        Ok(())
    }
}

/// A failed or unwound recovery never makes the occupied slot reusable.
struct Resolution<'a> {
    shared: &'a Shared,
    id: TransactionId,
    finished: bool,
}
impl Resolution<'_> {
    fn finish(mut self, result: Result<Outcome>) -> Result<Outcome> {
        let mut lanes = self.shared.lanes.lock().expect("coordinator lanes");
        lanes[self.id.worker as usize] = if result.is_ok() {
            Lane::Free
        } else {
            Lane::Pending(self.id)
        };
        self.finished = true;
        result
    }
}
impl Drop for Resolution<'_> {
    fn drop(&mut self) {
        if !self.finished {
            self.shared.lanes.lock().expect("coordinator lanes")[self.id.worker as usize] =
                Lane::Pending(self.id);
        }
    }
}

/// One bounded recovery worker per backend. It holds no strong runtime owner
/// while idle, visits pending slots fairly, and never executes transaction bodies.
struct Cleanup {
    stop: SyncSender<()>,
    thread: Option<JoinHandle<()>>,
}
impl Cleanup {
    fn start(shared: Weak<Shared>) -> Result<Self> {
        let (stop, stopped) = mpsc::sync_channel(1);
        let thread = thread::Builder::new()
            .name("mako-kv-cleanup".into())
            .spawn(move || {
                let mut cursor = 0;
                while matches!(
                    stopped.recv_timeout(Duration::from_secs(1)),
                    Err(mpsc::RecvTimeoutError::Timeout)
                ) {
                    let Some(shared) = shared.upgrade() else {
                        break;
                    };
                    if !shared
                        ._owner
                        .ready
                        .load(std::sync::atomic::Ordering::Acquire)
                        || shared.reserve_recovered_streams().is_err()
                    {
                        continue;
                    }
                    let candidate = {
                        let mut lanes = shared.lanes.lock().expect("coordinator lanes");
                        let count = lanes.len();
                        (0..count).find_map(|offset| {
                            let index = (cursor + offset) % count;
                            if let Lane::Pending(id) = lanes[index] {
                                lanes[index] = Lane::Resolving;
                                cursor = (index + 1) % count;
                                Some(id)
                            } else {
                                None
                            }
                        })
                    };
                    if let Some(id) = candidate {
                        let _ = shared.resolve_claimed(id);
                    }
                }
            })
            .map_err(io_error)?;
        Ok(Self {
            stop,
            thread: Some(thread),
        })
    }
}
impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = self.stop.try_send(());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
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
            .name("mako-kv-node".into())
            .spawn(move || match RunningNode::start(config).map_err(convert) {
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
/// Shared ownership of one embedded shard and its affine coordinator streams.
/// Clone the Arc across API handles; begin does not start another shard server.
pub struct RuntimeBackend {
    shared: Arc<Shared>,
    _cleanup: Arc<Cleanup>,
    readers: Arc<ReadMaintenance>,
}
impl Backend for RuntimeBackend {
    fn ready(&self) -> bool {
        self.shared
            ._owner
            .ready
            .load(std::sync::atomic::Ordering::Acquire)
    }
    fn begin(&self) -> Result<Box<dyn Session>> {
        self.begin_access(TableScope::Raw)
    }
    fn begin_sql(&self, table: u64) -> Result<Box<dyn Session>> {
        self.begin_sql_scoped(SqlScope::new(table, Vec::new())?)
    }
    fn begin_sql_scoped(&self, scope: SqlScope) -> Result<Box<dyn Session>> {
        self.begin_sql_scopes(scope.into())
    }
    fn begin_sql_scopes(&self, scopes: SqlScopes) -> Result<Box<dyn Session>> {
        for scope in scopes.as_slice() {
            let spec = self.shared.node.schema.spec(scope.table()).map_err(convert)?;
            if spec.access != TableAccess::Sql {
                return Err(Error::invalid("SQL requires configured SQL-owned tables"));
            }
        }
        self.begin_access(TableScope::Sql(scopes))
    }
    fn read_sql_metadata(&self, scope: SqlScope, key: &[u8]) -> Result<crate::MetadataRead> {
        scope.check_point(scope.table(), key)?;
        let spec = self
            .shared
            .node
            .schema
            .spec(scope.table())
            .map_err(convert)?;
        if spec.access != TableAccess::Sql {
            return Err(Error::invalid("SQL requires a configured SQL-owned table"));
        }
        let session = begin_access(
            &self.shared,
            &self._cleanup,
            &self.readers,
            TableScope::Sql(scope.clone().into()),
        )?;
        let transaction = session.id();
        // This private one-point operation does not capture a SQL reader or
        // expose the live session. OCC certifies the value at completion.
        let value = match session.call(Command::Get(scope.table(), key.to_vec())) {
            Ok(Response::Value(value)) => value,
            Ok(_) => unreachable!(),
            Err(operation) => {
                return Err(match session.rollback() {
                    Ok(()) => operation,
                    Err(cleanup) => Error::new(
                        if operation.kind() == ErrorKind::UnknownCommit {
                            ErrorKind::UnknownCommit
                        } else {
                            cleanup.kind()
                        },
                        format!("{operation}; metadata read cleanup failed: {cleanup}"),
                    )
                    .with_transaction(transaction),
                });
            }
        };
        session.commit()?;
        Ok(crate::MetadataRead { transaction, value })
    }
    fn checkpoint_sql(&self, scope: SqlScope) -> Result<Vec<crate::Checkpoint>> {
        let spec = self
            .shared
            .node
            .schema
            .spec(scope.table())
            .map_err(convert)?;
        if spec.access != TableAccess::Sql {
            return Err(Error::invalid("SQL requires a configured SQL-owned table"));
        }
        let mut client = Client::new(
            self.shared.node.network.clone(),
            self.shared.config.peers.clone(),
            w::Stream {
                node: self.shared.config.owner,
                worker: 0,
            },
            0,
            TIMEOUT,
        )
        .map_err(convert)?;
        for (&owner, replicas) in &self.shared.config.replica_groups {
            client
                .set_replicas(owner, replicas.clone())
                .map_err(convert)?;
        }
        // No coordinator lane or transaction identity is allocated. Native
        // checkpoints execute through the participant control service.
        client
            .checkpoint(self.shared.node.store.clone())
            .map(|cuts| {
                cuts.into_iter()
                    .map(|cut| crate::Checkpoint {
                        owner: cut.owner,
                        index: cut.index,
                        term: cut.term,
                    })
                    .collect()
            })
            .map_err(|error| {
                if matches!(
                    error.code,
                    w::ErrorCode::Unknown | w::ErrorCode::CommittedFailure
                ) {
                    Error::new(ErrorKind::Incomplete, error.to_string())
                } else {
                    convert(error)
                }
            })
    }
    fn resolve(&self, id: TransactionId) -> Result<Outcome> {
        if id.coordinator != self.shared.config.owner
            || id.worker >= self.shared.config.workers
            || id.incarnation == 0
            || id.attempt == 0
        {
            return Err(Error::invalid(
                "identity belongs to another coordinator or invalid stream",
            ));
        }
        {
            let mut lanes = self.shared.lanes.lock().expect("coordinator lanes");
            match lanes[id.worker as usize] {
                Lane::Free => (),
                Lane::Pending(saved) if saved == id => (),
                _ => {
                    return Err(Error::new(
                        ErrorKind::Busy,
                        "stream has a live or different pending transaction",
                    ))
                }
            }
            lanes[id.worker as usize] = Lane::Resolving;
        }
        self.shared.resolve_claimed(id)
    }
}

/// Checked on both live sessions and exported readers. The SQL entry point
/// cannot read or mutate any other physical table.
#[derive(Clone)]
enum TableScope {
    Raw,
    Sql(SqlScopes),
}
impl TableScope {
    fn check(&self, shared: &Shared, table: u64, id: TransactionId) -> Result<()> {
        let result = match self {
            Self::Raw => shared.node.schema.require_raw(table).map_err(convert),
            Self::Sql(owned) if owned.as_slice().iter().any(|scope| scope.table() == table) => Ok(()),
            Self::Sql(_) => Err(Error::invalid("table is outside this SQL storage session")),
        };
        result.map_err(|e| e.with_transaction(id))
    }
    fn point(&self, shared: &Shared, table: u64, key: &[u8], id: TransactionId) -> Result<()> {
        self.check(shared, table, id)?;
        if let Self::Sql(scope) = self {
            scope
                .check_point(table, key)
                .map_err(|e| e.with_transaction(id))?;
        }
        Ok(())
    }
    fn range(
        &self,
        shared: &Shared,
        table: u64,
        lower: &Bound,
        upper: &Bound,
        id: TransactionId,
    ) -> Result<()> {
        self.check(shared, table, id)?;
        if let Self::Sql(scope) = self {
            scope
                .check_range(table, lower, upper)
                .map_err(|e| e.with_transaction(id))?;
        }
        Ok(())
    }
}
impl RuntimeBackend {
    fn begin_access(&self, access: TableScope) -> Result<Box<dyn Session>> {
        begin_access(&self.shared, &self._cleanup, &self.readers, access)
            .map(|session| session as Box<dyn Session>)
    }
}

fn begin_access(
    shared: &Arc<Shared>,
    cleanup: &Arc<Cleanup>,
    readers: &Arc<ReadMaintenance>,
    access: TableScope,
) -> Result<Box<NativeSession>> {
    shared.reserve_recovered_streams()?;
    let index = {
        let mut lanes = shared.lanes.lock().expect("coordinator lanes");
        let index = lanes
            .iter()
            .position(|lane| matches!(lane, Lane::Free))
            .ok_or_else(|| {
                Error::new(
                    ErrorKind::Busy,
                    "all coordinator streams are occupied or awaiting resolution",
                )
            })?;
        lanes[index] = Lane::Starting;
        index
    };
    let (send, receive) = mpsc::sync_channel(1);
    let (ready, wait) = mpsc::sync_channel(1);
    let done = match shared.workers.start(shared.clone(), index, receive, ready) {
        Ok(done) => done,
        Err(error) => {
            shared.lanes.lock().expect("coordinator lanes")[index] = Lane::Free;
            return Err(error);
        }
    };
    match wait.recv() {
        Ok(Ok((id, authority))) => Ok(Box::new(NativeSession {
            shared: shared.clone(),
            index,
            id,
            authority,
            send,
            done: Some(done),
            readers: readers.clone(),
            _cleanup: cleanup.clone(),
            exported: None,
            connection: None,
            prior_views: Vec::new(),
            prior_connections: Vec::new(),
            access,
            captured: false,
            admitted: None,
            aliases: std::collections::BTreeMap::new(),
            alias_exports: std::collections::BTreeMap::new(),
            alias_modes: std::collections::BTreeMap::new(),
            inherited_aliases: std::collections::BTreeMap::new(),
            alias_connections: std::collections::BTreeMap::new(),
            alias_connection_sources: std::collections::BTreeMap::new(),
        })),
        failure => {
            drop(send);
            let completed = shared.workers.finish(index, done);
            let mut lanes = shared.lanes.lock().expect("coordinator lanes");
            if let Lane::Finishing(id) = lanes[index] {
                lanes[index] = Lane::Pending(id);
            } else if completed && matches!(lanes[index], Lane::Starting) {
                lanes[index] = Lane::Free;
            }
            Err(failure
                .unwrap_or_else(|_| {
                    Err(Error::new(
                        ErrorKind::IOError,
                        "coordinator failed to initialize",
                    ))
                })
                .unwrap_err())
        }
    }
}

enum Command {
    Snapshot(w::ReadSnapshot),
    ScanPage(u64, Bound, Bound, bool),
    CaptureReadView(Option<sto_core::protocol::scope_set::ScopeSet>),
    ExtendCatalogs(sto_core::protocol::scope_set::ScopeSet),
    CaptureAlias(sto_core::protocol::write_reservations::Scope),
    ValidateAlias(client::CatalogReadView),
    CatalogSnapshot(client::CatalogReadView),
    AdmitAlias(client::CatalogReadView, WriteMode),
    GetAlias(client::CatalogReadView, Vec<u8>),
    MutateAlias(client::CatalogReadView, w::Mutation, Vec<u8>, Vec<u8>),
    ScanAlias(client::CatalogReadView, Bound, Bound, bool),
    ExportAlias(client::CatalogReadView),
    ExcludeAliasReaders(client::CatalogReadView),
    ExportAliasConnection(client::CatalogReadView),
    BindAliasConnection(client::CatalogReadView, Arc<mako_runtime::retained_connection::RetainedConnection>),
    ExcludeAliasConnections(client::CatalogReadView),
    CheckReadView,
    AdmitWrite,
    AdmitCatalogs(sto_core::protocol::write_reservations::ClaimSet),
    BindExclusionSource(Arc<mako_runtime::retained_client::RetainedReadView>),
    BindAliasReadSource(client::CatalogReadView, Arc<mako_runtime::retained_client::RetainedReadView>),
    CheckAliasReadSource(client::CatalogReadView),
    ExcludeReaders(sto_core::protocol::write_reservations::Scope),
    BindConnectionSource(Arc<mako_runtime::retained_connection::RetainedConnection>),
    ExcludeConnections(sto_core::protocol::write_reservations::Scope),
    ExportReadView,
    ExportConnection,
    Get(u64, Vec<u8>),
    Put(u64, Vec<u8>, Vec<u8>),
    Delete(u64, Vec<u8>),
    Scan(u64, Bound, Bound, bool, usize),
    Commit,
    Abort,
}
enum Response {
    Unit,
    Bool(bool),
    Admission(WriteAdmission),
    CatalogAdmission(crate::CatalogAdmission),
    AliasCapture(client::CatalogCapture),
    CatalogSnapshot(Vec<(u32, u64, u64, u64)>),
    Exclusion(crate::ReaderExclusion),
    Value(Option<Vec<u8>>),
    Rows(Vec<Row>),
    ReadView(Arc<mako_runtime::retained_client::RetainedReadView>),
    Connection(Arc<mako_runtime::retained_connection::RetainedConnection>),
}
type Work = (Command, SyncSender<Result<Response>>);
struct NativeSession {
    shared: Arc<Shared>,
    index: usize,
    id: TransactionId,
    authority: Option<u64>,
    send: SyncSender<Work>,
    done: Option<Receiver<()>>,
    readers: Arc<ReadMaintenance>,
    _cleanup: Arc<Cleanup>,
    exported: Option<Arc<NativeReadView>>,
    connection: Option<Arc<NativeConnection>>,
    prior_views: Vec<Arc<NativeReadView>>,
    prior_connections: Vec<Arc<NativeConnection>>,
    access: TableScope,
    captured: bool,
    admitted: Option<SqlWriteModes>,
    aliases: std::collections::BTreeMap<u64, client::CatalogReadView>,
    alias_modes: std::collections::BTreeMap<u64, WriteMode>,
    inherited_aliases: std::collections::BTreeMap<u64, Arc<NativeReadView>>,
    alias_exports: std::collections::BTreeMap<u64, Arc<NativeReadView>>,
    alias_connections: std::collections::BTreeMap<u64, Arc<NativeConnection>>,
    alias_connection_sources: std::collections::BTreeMap<u64, Arc<dyn ConnectionLease>>,
}
impl NativeSession {
    fn ensure_sql_read_view(&mut self) -> Result<()> {
        if matches!(self.access, TableScope::Sql(_)) && !self.captured {
            self.capture_read_view()?;
        }
        Ok(())
    }
    fn admit_sql_mutation(&mut self, table: u64, key: &[u8]) -> Result<()> {
        if let TableScope::Sql(scopes) = &self.access {
            let scope = scopes.scope_for_point(table, key)?.clone();
            let admission = self.admit_catalog_writes((scope, WriteMode::Shared).into())?;
            crate::scope::admission_result(admission).map_err(|e| e.with_transaction(self.id))?;
        }
        Ok(())
    }
    fn call(&self, command: Command) -> Result<Response> {
        let (send, receive) = mpsc::sync_channel(1);
        self.send
            .send((command, send))
            .map_err(|_| self.disconnected())?;
        receive.recv().map_err(|_| self.disconnected())?
    }
    fn disconnected(&self) -> Error {
        Error::new(
            ErrorKind::UnknownCommit,
            "coordinator lane stopped; resolve the saved identity",
        )
        .with_transaction(self.id)
    }
    fn finish(&mut self, command: Command) -> Result<()> {
        let committing = matches!(command, Command::Commit);
        let result = self.call(command).map(|_| ());
        if let Some(done) = self.done.take() {
            if !self.shared.workers.finish(self.index, done) {
                self.shared.lanes.lock().expect("coordinator lanes")[self.index] =
                    Lane::Pending(self.id);
                self.invalidate_exports();
                return Err(self.disconnected());
            }
        }
        // Release only after the caller received the terminal result and the
        // owner destroyed its client and native worker. A lost reply must never
        // create a stream reuse window.
        self.shared.lanes.lock().expect("coordinator lanes")[self.index] = if matches!(&result, Err(e) if e.kind() == ErrorKind::UnknownCommit)
        {
            Lane::Pending(self.id)
        } else {
            Lane::Free
        };
        if matches!(&result, Err(e) if e.kind() == ErrorKind::UnknownCommit) {
            self.invalidate_exports();
        } else {
            let outcome = if committing && (result.is_ok() || matches!(&result, Err(e) if e.kind() == ErrorKind::CommittedFailure)) {
                Outcome::Commit
            } else { Outcome::Abort };
            for view in self.exported.iter().chain(&self.prior_views).chain(self.alias_exports.values()) {
                view.confirm_inherited(outcome);
            }
        }
        result
    }
    fn invalidate_exports(&self) {
        for connection in self.connection.iter().chain(&self.prior_connections).chain(self.alias_connections.values()) {
            connection.inner.invalidate(w::Error::new(w::ErrorCode::Unknown,
                "owned completion reply was lost; connection cannot be restored"));
        }
        for view in self.exported.iter().chain(&self.prior_views).chain(self.alias_exports.values()) {
            view.invalidate(w::Error::new(
                w::ErrorCode::Unknown,
                "owned completion reply was lost; retained reader cannot be restored",
            ));
        }
    }
}
impl Session for NativeSession {
    fn track_catalog_publication(&mut self, alias: &crate::CatalogAlias)
        -> Result<Option<Arc<dyn crate::CatalogPublication>>>
    {
        self.checked_alias(alias)?;
        if self.inherited_source(alias).is_some() { return Ok(None); }
        let base = self.catalog_snapshot(alias)?;
        // CatalogSnapshot uses the physical publication generation. Alias
        // reader counters are scoped, can start at zero after registration,
        // and cannot be compared to that identity. The original whole view
        // attests total source mutations; published() also checks that its
        // captured generation matches this alias's independently captured base.
        self.export_read_view()?;
        let reader = self.exported.as_ref().expect("exported publication source").clone();
        Ok(Some(Arc::new(readers::Publication { base, reader })))
    }
    fn authority(&self) -> Option<u64> {
        self.authority
    }
    fn export_alias_connection(&mut self, alias: &crate::CatalogAlias) -> Result<Arc<dyn ConnectionLease>> {
        self.export_alias_membership(alias)
    }
    fn bind_alias_connection(&mut self, alias: &crate::CatalogAlias, source: Arc<dyn ConnectionLease>) -> Result<()> {
        self.bind_alias_membership(alias, source)
    }
    fn exclude_alias_connections(&mut self, alias: &crate::CatalogAlias) -> Result<crate::ReaderExclusion> {
        let view = self.checked_alias(alias)?;
        if self.alias_modes.get(&alias.serial()) != Some(&WriteMode::Reserved) {
            return Err(Error::invalid("alias connection exclusion requires its Reserved writer").with_transaction(self.id));
        }
        match self.call(Command::ExcludeAliasConnections(view))? {
            Response::Exclusion(admission) => Ok(admission),
            _ => unreachable!(),
        }
    }
    fn export_catalog_alias(&mut self, alias: &crate::CatalogAlias) -> Result<Arc<dyn ReadView>> {
        let native = self.checked_alias(alias)?;
        if let Some(view) = self.alias_exports.get(&alias.serial()) {
            return Ok(view.clone());
        }
        let (inner, completion) = if let Some(source) = self.inherited_source(alias) {
            self.call(Command::CheckAliasReadSource(native))?;
            source.check()?;
            (source.inner.clone(), Some(Arc::new(alias_completion::AliasCompletion::new(self.id))))
        } else {
            let Response::ReadView(inner) = self.call(Command::ExportAlias(native))? else { unreachable!() };
            self.readers.register(&inner)?;
            (inner, None)
        };
        let view = Arc::new(NativeReadView {
            inner, shared: self.shared.clone(), _maintenance: self.readers.clone(),
            _cleanup: self._cleanup.clone(), id: self.id,
            access: TableScope::Sql(alias.scope().clone().into()), alias: true, completion,
        });
        self.alias_exports.insert(alias.serial(), view.clone());
        Ok(view)
    }
    fn inherit_catalog_alias(&mut self, scope: SqlScope, source: Arc<dyn ReadView>) -> Result<crate::AliasCapture> {
        self.inherit_alias(scope, source)
    }
    fn capture_catalog_alias(&mut self, scope: SqlScope) -> Result<crate::AliasCapture> {
        self.capture_alias(scope)
    }
    fn admit_alias_write(&mut self, alias: &crate::CatalogAlias, mode: WriteMode) -> Result<WriteAdmission> {
        self.admit_alias(alias, mode)
    }
    fn exclude_alias_readers(&mut self, alias: &crate::CatalogAlias) -> Result<crate::ReaderExclusion> {
        let view = self.checked_alias(alias)?;
        if self.alias_modes.get(&alias.serial()) != Some(&WriteMode::Reserved) {
            return Err(Error::invalid("alias exclusion requires its Reserved writer")
                .with_transaction(self.id));
        }
        match self.call(Command::ExcludeAliasReaders(view))? {
            Response::Exclusion(admission) => Ok(admission),
            _ => unreachable!(),
        }
    }
    fn get_alias(&mut self, alias: &crate::CatalogAlias, key: &[u8]) -> Result<Option<Vec<u8>>> {
        let view = self.alias_point(alias, key)?;
        if let Some(source) = self.inherited_source(alias) {
            self.call(Command::CheckAliasReadSource(view))?;
            return source.get(alias.scope().table(), key);
        }
        match self.call(Command::GetAlias(view, key.to_vec()))? {
            Response::Value(value) => Ok(value),
            _ => unreachable!(),
        }
    }
    fn validate_catalog_alias(&mut self, alias: &crate::CatalogAlias) -> Result<bool> {
        let view = self.checked_alias(alias)?;
        // Inherited data has a separate completed-reader authority. Preserve
        // its ordinary read path until that authority can be validated here.
        if self.inherited_source(alias).is_some() {
            return Ok(false);
        }
        match self.call(Command::ValidateAlias(view))? {
            Response::Unit => Ok(true),
            _ => unreachable!(),
        }
    }
    fn catalog_snapshot(&mut self, alias: &crate::CatalogAlias) -> Result<crate::CatalogSnapshot> {
        let view = self.checked_alias(alias)?;
        if self.inherited_source(alias).is_some() {
            return Err(Error::unsupported("inherited catalog snapshot identity is unavailable")
                .with_transaction(self.id));
        }
        let Response::CatalogSnapshot(participants) = self.call(Command::CatalogSnapshot(view))? else {
            unreachable!("catalog snapshot response")
        };
        crate::CatalogSnapshot::new(alias.scope().clone(), participants)
            .map_err(|error| error.with_transaction(self.id))
    }
    fn put_alias(&mut self, alias: &crate::CatalogAlias, key: &[u8], value: &[u8]) -> Result<()> {
        self.mutate_alias(alias, key, Some(value))
    }
    fn delete_alias(&mut self, alias: &crate::CatalogAlias, key: &[u8]) -> Result<()> {
        self.mutate_alias(alias, key, None)
    }
    fn scan_alias_page(
        &mut self, alias: &crate::CatalogAlias, lower: Bound, upper: Bound, reverse: bool,
    ) -> Result<Vec<Row>> {
        let view = self.checked_alias(alias)?;
        alias.scope().check_range(alias.scope().table(), &lower, &upper)
            .map_err(|e| e.with_transaction(self.id))?;
        if let Some(source) = self.inherited_source(alias) {
            self.call(Command::CheckAliasReadSource(view))?;
            return source.scan(alias.scope().table(), lower, upper, reverse, 1);
        }
        match self.call(Command::ScanAlias(view, lower, upper, reverse))? {
            Response::Rows(rows) => Ok(rows),
            _ => unreachable!(),
        }
    }
    fn set_read_snapshot(&mut self, snapshot: w::ReadSnapshot) -> Result<()> {
        if !matches!(self.access, TableScope::Raw) {
            return Err(Error::unsupported("SQL sessions require certified read views"));
        }
        self.call(Command::Snapshot(snapshot)).map(|_| ())
    }
    fn scan_page(&mut self, table: u64, lower: Bound, upper: Bound, reverse: bool) -> Result<Vec<Row>> {
        self.access.range(&self.shared, table, &lower, &upper, self.id)?;
        match self.call(Command::ScanPage(table, lower, upper, reverse))? {
            Response::Rows(rows) => Ok(rows),
            _ => unreachable!(),
        }
    }
    fn scan_captured_page(&mut self, table: u64, lower: Bound, upper: Bound, reverse: bool) -> Result<Vec<Row>> {
        if !self.captured {
            return Err(Error::invalid("paged certified reads require a captured view").with_transaction(self.id));
        }
        self.scan_page(table, lower, upper, reverse)
    }
    fn sql_scope(&self) -> Option<SqlScope> {
        match &self.access {
            TableScope::Raw => None,
            TableScope::Sql(scopes) => scopes.single().ok().cloned(),
        }
    }
    fn sql_scopes(&self) -> Option<SqlScopes> {
        match &self.access {
            TableScope::Raw => None,
            TableScope::Sql(scopes) => Some(scopes.clone()),
        }
    }
    fn admit_write(&mut self) -> Result<bool> {
        if matches!(self.access, TableScope::Sql(_)) {
            let admission = self.admit_write_mode(WriteMode::Shared)?;
            return Ok(admission == WriteAdmission::Admitted);
        }
        match self.call(Command::AdmitWrite)? {
            Response::Bool(admitted) => Ok(admitted),
            _ => unreachable!(),
        }
    }
    fn admit_write_mode(&mut self, mode: WriteMode) -> Result<WriteAdmission> {
        if let TableScope::Sql(scopes) = &self.access {
            return self.admit_catalog_writes(SqlWriteModes::uniform(scopes, mode));
        }
        match mode {
            WriteMode::Shared => self.admit_write().map(|yes| {
                if yes { WriteAdmission::Admitted } else { WriteAdmission::SnapshotChanged }
            }),
            WriteMode::Reserved => Err(Error::unsupported("reserved admission requires SQL scopes")
                .with_transaction(self.id)),
        }
    }
    fn admit_catalog_writes(&mut self, modes: SqlWriteModes) -> Result<WriteAdmission> {
        self.admit_catalog_modes(modes)
    }
    fn exclude_readers(&mut self) -> Result<crate::ReaderExclusion> {
        self.exclude_catalog_readers(self.single_sql_scope()?)
    }
    fn exclude_catalog_readers(&mut self, scope: SqlScope) -> Result<crate::ReaderExclusion> {
        self.exclude_catalog(scope, false)
    }
    fn exclude_connections(&mut self) -> Result<crate::ReaderExclusion> {
        self.exclude_catalog_connections(self.single_sql_scope()?)
    }
    fn exclude_catalog_connections(&mut self, scope: SqlScope) -> Result<crate::ReaderExclusion> {
        self.exclude_catalog(scope, true)
    }
    fn export_read_view(&mut self) -> Result<Arc<dyn ReadView>> {
        self.ensure_sql_read_view()?;
        if let Some(view) = &self.exported {
            return Ok(view.clone());
        }
        let Response::ReadView(inner) = self.call(Command::ExportReadView)? else {
            unreachable!()
        };
        self.readers.register(&inner)?;
        let view = Arc::new(NativeReadView {
            inner,
            shared: self.shared.clone(),
            _maintenance: self.readers.clone(),
            _cleanup: self._cleanup.clone(),
            id: self.id,
            access: self.access.clone(),
            alias: false,
            completion: None,
        });
        self.exported = Some(view.clone());
        Ok(view)
    }
    fn export_connection(&mut self) -> Result<Arc<dyn ConnectionLease>> {
        if !matches!(self.access, TableScope::Sql(_)) {
            return Err(Error::unsupported("connection membership requires a SQL scope").with_transaction(self.id));
        }
        self.ensure_sql_read_view()?;
        if let Some(connection) = &self.connection { return Ok(connection.clone()); }
        let Response::Connection(inner) = self.call(Command::ExportConnection)? else { unreachable!() };
        self.readers.register_connection(&inner)?;
        let connection = Arc::new(NativeConnection {
            inner,
            shared: self.shared.clone(),
            access: self.access.clone(),
            _maintenance: self.readers.clone(),
            _cleanup: self._cleanup.clone(),
            id: self.id,
        });
        self.connection = Some(connection.clone());
        Ok(connection)
    }
    fn extend_catalog_scopes(&mut self, desired: SqlScopes) -> Result<crate::CatalogAdmission> {
        self.extend_catalog_access(desired)
    }
    fn capture_read_view(&mut self) -> Result<()> {
        let scope = self.sql_scopes().map(|scopes| scopes.native());
        self.call(Command::CaptureReadView(scope))?;
        self.captured = true;
        Ok(())
    }
    fn read_view_is_current(&mut self) -> Result<bool> {
        match self.call(Command::CheckReadView)? {
            Response::Bool(current) => Ok(current),
            _ => unreachable!(),
        }
    }
    fn id(&self) -> TransactionId {
        self.id
    }
    fn get(&mut self, table: u64, key: &[u8]) -> Result<Option<Vec<u8>>> {
        self.access.point(&self.shared, table, key, self.id)?;
        self.ensure_sql_read_view()?;
        match self.call(Command::Get(table, key.to_vec()))? {
            Response::Value(v) => Ok(v),
            _ => unreachable!(),
        }
    }
    fn put(&mut self, table: u64, key: &[u8], value: &[u8]) -> Result<()> {
        self.access.point(&self.shared, table, key, self.id)?;
        self.admit_sql_mutation(table, key)?;
        self.call(Command::Put(table, key.to_vec(), value.to_vec()))
            .map(|_| ())
    }
    fn delete(&mut self, table: u64, key: &[u8]) -> Result<()> {
        self.access.point(&self.shared, table, key, self.id)?;
        self.admit_sql_mutation(table, key)?;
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
        self.access
            .range(&self.shared, table, &lower, &upper, self.id)?;
        self.ensure_sql_read_view()?;
        match self.call(Command::Scan(table, lower, upper, reverse, limit))? {
            Response::Rows(v) => Ok(v),
            _ => unreachable!(),
        }
    }
    fn commit(mut self: Box<Self>) -> Result<()> {
        self.finish(Command::Commit)
    }
    fn rollback(mut self: Box<Self>) -> Result<()> {
        self.finish(Command::Abort)
    }
}
impl Drop for NativeSession {
    fn drop(&mut self) {
        if self.done.is_some() {
            self.invalidate_exports();
            let _ = self.finish(Command::Abort);
        }
    }
}

fn lane(
    shared: Arc<Shared>,
    index: usize,
    receive: Receiver<Work>,
    ready: SyncSender<Result<(TransactionId, Option<u64>)>>,
) {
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
            let _ = ready.send(Err(convert(error)));
            return;
        }
    };
    let (result, reply) = serve(&shared, index, &mut client, &mut worker, receive, &ready);
    let id = client.last_attempt_id();
    let fenced = client.is_fenced();
    {
        let mut lanes = shared.lanes.lock().expect("coordinator lanes");
        let started = matches!(lanes[index], Lane::Active);
        lanes[index] = if fenced || (started && reply.is_none()) {
            Lane::Finishing(id)
        } else if started {
            Lane::Active
        } else {
            Lane::Starting
        };
    }
    let result = result.map_err(|error| {
        if fenced {
            Error::new(ErrorKind::UnknownCommit, error.to_string()).with_transaction(id)
        } else {
            convert(error)
        }
    });
    #[cfg(feature = "test-hooks")]
    finishing_pause::after(id);
    if let Some(reply) = reply {
        let _ = reply.send(result.map(|()| Response::Unit));
    } else if let Err(error) = result {
        let _ = ready.send(Err(error));
    }
}

/// Hold a terminal command thread before it returns, to qualify slot ownership.
#[cfg(feature = "test-hooks")]
#[doc(hidden)]
pub mod finishing_pause {
    use super::{
        mpsc, Duration, Error, ErrorKind, Mutex, Receiver, Result, SyncSender, TransactionId,
    };
    struct Hook {
        id: TransactionId,
        reached: SyncSender<()>,
        resume: Receiver<bool>,
    }
    static HOOK: Mutex<Option<Hook>> = Mutex::new(None);
    pub struct Pause {
        id: TransactionId,
        reached: Receiver<()>,
        resume: SyncSender<bool>,
    }
    pub fn arm(id: TransactionId) -> Result<Pause> {
        let mut slot = HOOK.lock().expect("finishing pause");
        if slot.is_some() {
            return Err(Error::new(ErrorKind::Busy, "finishing pause occupied"));
        }
        let (reached, wait) = mpsc::sync_channel(1);
        let (resume, paused) = mpsc::sync_channel(1);
        *slot = Some(Hook {
            id,
            reached,
            resume: paused,
        });
        Ok(Pause {
            id,
            reached: wait,
            resume,
        })
    }
    impl Pause {
        pub fn wait_reached(&self) {
            self.reached
                .recv_timeout(Duration::from_secs(10))
                .expect("terminal command did not reach pause");
        }
        /// Unwind the owner after its terminal operation, before replying.
        pub fn fail_worker(self) {
            self.resume.send(false).expect("terminal worker stopped");
        }
    }
    impl Drop for Pause {
        fn drop(&mut self) {
            let mut slot = HOOK.lock().expect("finishing pause");
            if slot.as_ref().is_some_and(|hook| hook.id == self.id) {
                slot.take();
            }
            let _ = self.resume.try_send(true);
        }
    }
    pub(super) fn after(id: TransactionId) {
        let hook = {
            let mut slot = HOOK.lock().expect("finishing pause");
            if slot.as_ref().is_some_and(|hook| hook.id == id) {
                slot.take()
            } else {
                None
            }
        };
        if let Some(hook) = hook {
            hook.reached
                .send(())
                .expect("finishing pause observer dropped");
            let resume = hook.resume
                .recv_timeout(Duration::from_secs(10))
                .expect("finishing pause release deadline");
            assert!(resume, "injected coordinator worker failure");
        }
    }
}
fn serve(
    shared: &Shared,
    index: usize,
    client: &mut Client,
    worker: &mut mako_storage_api::Worker,
    receive: Receiver<Work>,
    ready: &SyncSender<Result<(TransactionId, Option<u64>)>>,
) -> (w::Result<()>, Option<SyncSender<Result<Response>>>) {
    let mut tx = match client.begin(shared.node.store.clone(), worker) {
        Ok(tx) => tx,
        Err(e) => return (Err(e), None),
    };
    shared.lanes.lock().expect("coordinator lanes")[index] = Lane::Active;
    if ready.send(Ok((tx.id(), tx.authority()))).is_err() {
        return (tx.abort(), None);
    }
    let mut retained_view = false;
    loop {
        let (command, reply) = match receive.recv_timeout(Duration::from_secs(5)) {
            Ok(work) => work,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if retained_view {
                    // heartbeat records any failure on the transaction. Keep
                    // the command lane so its next caller receives that error.
                    let _ = tx.heartbeat();
                }
                continue;
            }
        };
        let scanning = matches!(&command, Command::Scan(..) | Command::ScanPage(..) | Command::ScanAlias(..));
        let table = |table| w::TableKey {
            table,
            warehouse: 0,
        };
        let result = match command {
            Command::Snapshot(snapshot) => tx.set_read_snapshot(snapshot).map(|()| Response::Unit),
            Command::ScanPage(t, l, u, r) => tx
                .scan_routed_page(&shared.node.schema, table(t), l, u, r)
                .map(Response::Rows),
            Command::CaptureReadView(scope) => match scope {
                Some(scopes) => tx.capture_catalog_read_view(scopes),
                None => tx.capture_read_view(),
            }
            .map(|()| {
                retained_view = true;
                Response::Unit
            }),
            Command::ExtendCatalogs(scopes) => tx.extend_catalog_scopes(scopes).map(Response::CatalogAdmission),
            Command::CaptureAlias(scope) => tx.capture_catalog_view(scope).map(Response::AliasCapture),
            Command::ValidateAlias(view) => tx.check_catalog_read_authority(&view).map(|()| Response::Unit),
            Command::CatalogSnapshot(view) => tx.catalog_snapshot(&view).map(Response::CatalogSnapshot),
            Command::AdmitAlias(view, mode) => tx.admit_catalog_writer(&view, mode).map(Response::Admission),
            Command::GetAlias(view, key) => tx
                .get_catalog_view_routed(&view, &shared.node.schema, table(view.scope().table()), &key)
                .map(Response::Value),
            Command::MutateAlias(view, mutation, key, value) => tx
                .mutate_catalog_view_routed(
                    &view, &shared.node.schema, table(view.scope().table()), mutation, &key, &value,
                )
                .map(|_| Response::Unit),
            Command::ScanAlias(view, lower, upper, reverse) => tx
                .scan_catalog_view_page(&view, &shared.node.schema, table(view.scope().table()), lower, upper, reverse)
                .map(Response::Rows),
            Command::ExportAlias(view) => tx.export_catalog_view(&view).map(Response::ReadView),
            Command::CheckReadView => tx.read_view_is_current().map(Response::Bool),
            Command::AdmitWrite => tx.admit_write().map(Response::Bool),
            Command::AdmitCatalogs(claims) => tx.admit_catalog_writes(claims).map(Response::Admission),
            Command::BindAliasReadSource(alias, source) => tx.bind_catalog_read_source(&alias, source).map(|()| Response::Unit),
            Command::CheckAliasReadSource(alias) => tx.check_catalog_read_source(&alias).map(|()| Response::Unit),
            Command::BindExclusionSource(source) => tx.bind_exclusion_source(source).map(|()| Response::Unit),
            Command::ExcludeAliasReaders(alias) => tx.exclude_catalog_alias_readers(&alias).map(Response::Exclusion),
            Command::ExcludeReaders(scope) => tx.exclude_catalog_readers(scope).map(Response::Exclusion),
            Command::BindConnectionSource(source) => tx.bind_connection_source(source).map(|()| Response::Unit),
            Command::ExcludeConnections(scope) => tx.exclude_catalog_connections(scope).map(Response::Exclusion),
            Command::ExportReadView => tx.export_read_view().map(Response::ReadView),
            Command::ExportConnection => tx.export_connection().map(Response::Connection),
            Command::ExportAliasConnection(alias) => tx.export_catalog_connection(&alias).map(Response::Connection),
            Command::BindAliasConnection(alias, source) => tx.bind_catalog_connection_source(&alias, source).map(|()| Response::Unit),
            Command::ExcludeAliasConnections(alias) => tx.exclude_catalog_alias_connections(&alias).map(Response::Exclusion),
            Command::Get(t, k) => tx
                .get_routed(&shared.node.schema, table(t), &k)
                .map(Response::Value),
            Command::Put(t, k, v) => tx
                .mutate_routed(&shared.node.schema, table(t), w::Mutation::Put, &k, &v)
                .map(|()| Response::Unit),
            Command::Delete(t, k) => {
                tx.get_routed(&shared.node.schema, table(t), &k)
                    .and_then(|value| {
                        // Native Remove has an existence precondition. KV delete
                        // succeeds for absence; retain that absence dependency.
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
            Command::Scan(t, l, u, r, n) => tx
                .scan_routed(&shared.node.schema, table(t), l, u, r, n)
                .map(Response::Rows),
            Command::Commit => {
                let result = tx.commit();
                #[cfg(any(test, feature = "test-hooks"))]
                if result.is_ok()
                    && DROP_COMMIT_REPLY.swap(false, std::sync::atomic::Ordering::Relaxed)
                {
                    return (result, None);
                }
                return (result, Some(reply));
            }
            Command::Abort => return (tx.abort(), Some(reply)),
        }
        .map_err(|error| {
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

fn convert(error: w::Error) -> Error {
    let kind = match error.code {
        w::ErrorCode::Conflict | w::ErrorCode::Busy => ErrorKind::Busy,
        w::ErrorCode::RouteChanged => ErrorKind::TryAgain,
        w::ErrorCode::Invalid | w::ErrorCode::Capacity => ErrorKind::InvalidArgument,
        w::ErrorCode::Unknown => ErrorKind::UnknownCommit,
        w::ErrorCode::CommittedFailure => ErrorKind::CommittedFailure,
        w::ErrorCode::Corruption => ErrorKind::Corruption,
        _ => ErrorKind::IOError,
    };
    Error::new(kind, error.to_string())
}
fn io_error(error: std::io::Error) -> Error {
    Error::new(ErrorKind::IOError, error.to_string())
}

#[cfg(any(test, feature = "test-hooks"))]
static DROP_COMMIT_REPLY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Drop one successful commit reply to exercise durable outcome resolution.
/// Test processes must isolate this injected failure from other transactions.
#[doc(hidden)]
#[cfg(feature = "test-hooks")]
pub fn drop_next_commit_reply() {
    DROP_COMMIT_REPLY.store(true, std::sync::atomic::Ordering::Relaxed);
}

#[cfg(test)]
mod storage_error_tests {
    use super::*;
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
}
