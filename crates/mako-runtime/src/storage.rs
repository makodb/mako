//! Shared application tables and the immutable admission view held by a lane.
use crate::{
    epoch::{EpochDomain, Pin},
    wire::*,
};
use mako_sharding::{
    catalog::{warehouse_coordinate, Coordinates},
    epoch_admission::AdmissionSnapshot,
    runtime::runtime,
    types::{Grant, RoutedGrant, Status},
};
use mako_storage_api as sto;
use parking_lot::RwLock;
use std::{
    collections::BTreeMap,
    sync::{atomic::AtomicU32, Arc, OnceLock},
    time::Instant,
};

#[cfg(all(test, feature = "rocksdb-engine"))]
#[path = "../tests/support/test_store.rs"]
pub(crate) mod test_store;

pub fn engine(error: sto::Error) -> Error {
    let code = match error.kind {
        sto::ErrorKind::Conflict => ErrorCode::Conflict,
        sto::ErrorKind::Capacity => ErrorCode::Capacity,
        sto::ErrorKind::UnknownOutcome => ErrorCode::Unknown,
        sto::ErrorKind::CommittedFailure => ErrorCode::CommittedFailure,
        sto::ErrorKind::InvalidUse => ErrorCode::Invalid,
        sto::ErrorKind::Fatal => ErrorCode::Fatal,
        sto::ErrorKind::Corruption => ErrorCode::Corruption,
        sto::ErrorKind::Busy => ErrorCode::Busy,
        sto::ErrorKind::SnapshotTooOld => ErrorCode::SnapshotTooOld,
    };
    Error::new(code, error.message)
}
pub fn shard_error(status: Status) -> Error {
    Error::new(
        match status {
            Status::Retry | Status::NotFound => ErrorCode::RouteChanged,
            Status::Busy => ErrorCode::Busy,
            Status::Exhausted => ErrorCode::Capacity,
            Status::Invalid => ErrorCode::Invalid,
            _ => ErrorCode::Fatal,
        },
        format!("sharding: {status:?}"),
    )
}
// Leader discovery also serves control traffic. A current leader can
// answer HELLO while its migration actor is still restoring the data view.
fn admission_error(permit: &dyn CommitPermit, status: Status) -> Error {
    if status == Status::Retry && permit.authority().is_some() {
        return permit
            .check()
            .err()
            .unwrap_or_else(|| Error::new(ErrorCode::Busy, "migration admission not ready"));
    }
    shard_error(status)
}
fn check(status: Status) -> Result<()> {
    if status == Status::Ok {
        Ok(())
    } else {
        Err(shard_error(status))
    }
}

pub use sto_core::protocol::contracts::{CommitLog, CommitPermit};
pub use sto_core::protocol::journal::MemoryLog;
use sto_core::protocol::journal::{Entry, Journal, Record, TransactionId};

struct StoreJournal {
    log: Arc<dyn CommitLog>,
}
impl Journal for StoreJournal {
    fn durable(&self) -> bool {
        self.log.durable()
    }
    fn apply(&self, record: &Record) -> Result<Entry> {
        self.log.health()?;
        self.log.apply(record)
    }
    fn lookup(&self, id: TransactionId) -> Result<Option<Entry>> {
        self.log.health()?;
        self.log.lookup(id)
    }
    fn entries(&self) -> Result<Vec<Entry>> {
        self.log.health()?;
        self.log.entries()
    }
}

#[derive(Clone)]
pub struct Table {
    pub tree: sto::Table,
    pub log_id: u16,
}
pub struct Store {
    #[cfg(feature = "logging")]
    pub(crate) raft: OnceLock<raft_host::Host>,
    #[cfg(feature = "logging")]
    pub(crate) local: OnceLock<Arc<crate::log::Log<crate::log::Mode>>>,
    // A first add takes this before pausing coordinators and holds it
    // through replay, even if the caller times out. Cleanup never needs it.
    #[cfg(feature = "logging")]
    pub(crate) journal_owner: RwLock<()>,
    // Pause new coordinators and first arrivals from other shards during
    // a history advance or the first add. Existing attempts must drain.
    #[cfg(feature = "logging")]
    pub(crate) coordinators: RwLock<()>,
    pub(crate) history: Arc<crate::history::Registry>,
    pub database: sto::Database,
    pub owner: u32,
    pub migration: bool,
    pub(crate) membership: OnceLock<Arc<crate::membership::Membership>>,
    pub epochs: Arc<EpochDomain>,
    pub(crate) ranges: Arc<mako_storage_api::range_lock::RangeLocks>,
    pub term: AtomicU32,
    pub log: Arc<dyn CommitLog>,
    pub journal: Arc<dyn Journal>,
    pub(crate) participants: OnceLock<Result<Arc<crate::receiver::ParticipantService>>>,
    pub(crate) endpoint: RwLock<Option<String>>,
    fault: Arc<RwLock<Option<Error>>>,
    tables: RwLock<BTreeMap<TableKey, Table>>,
    quarantine: parking_lot::Mutex<Vec<Protection>>,
    materializer: RwLock<Option<Arc<Materializer>>>,
}
type Materializer = dyn Fn(TableKey) -> Result<Table> + Send + Sync;
impl Store {
    #[cfg(feature = "masstree-engine")]
    pub fn new(owner: u32, migration: bool, log: Arc<dyn CommitLog>) -> Result<Arc<Self>> {
        Self::with_engine(
            owner,
            migration,
            log,
            mako_storage_masstree::database().map_err(engine)?,
        )
    }
    pub fn with_engine(
        owner: u32,
        migration: bool,
        log: Arc<dyn CommitLog>,
        database: sto::Database,
    ) -> Result<Arc<Self>> {
        let epochs = Arc::new(EpochDomain::default());
        Ok(Arc::new(Self {
            #[cfg(feature = "logging")]
            raft: OnceLock::new(),
            #[cfg(feature = "logging")]
            local: OnceLock::new(),
            #[cfg(feature = "logging")]
            journal_owner: RwLock::new(()),
            #[cfg(feature = "logging")]
            coordinators: RwLock::new(()),
            database,
            history: Arc::default(),
            owner,
            migration,
            membership: OnceLock::new(),
            ranges: mako_storage_api::range_lock::RangeLocks::new(epochs.clone()),
            epochs,
            term: AtomicU32::new(0),
            journal: Arc::new(StoreJournal { log: log.clone() }),
            participants: OnceLock::new(),
            endpoint: RwLock::new(None),
            fault: Arc::new(RwLock::new(None)),
            log,
            tables: RwLock::new(BTreeMap::new()),
            quarantine: parking_lot::Mutex::new(Vec::new()),
            materializer: RwLock::new(None),
        }))
    }
    pub fn open(&self, worker: &mut sto::Worker, key: TableKey, log_id: u16) -> Result<Table> {
        if !worker.belongs_to(&self.database) {
            return Err(Error::new(
                ErrorCode::Invalid,
                "worker belongs to another database",
            ));
        }
        let mut tables = self.tables.write();
        if let Some(table) = tables.get(&key) {
            if table.log_id != log_id {
                return Err(Error::new(ErrorCode::Invalid, "table log ID changed"));
            }
            return Ok(table.clone());
        }
        if tables.values().any(|table| table.log_id == log_id) {
            return Err(Error::new(
                ErrorCode::Invalid,
                "duplicate physical table log ID",
            ));
        }
        let table = Table {
            tree: worker
                .create_table(sto::TableConfig {
                    id: u64::from(log_id),
                })
                .map_err(engine)?,
            log_id,
        };
        tables.insert(key, table.clone());
        Ok(table)
    }
    pub fn table(&self, key: TableKey) -> Result<Table> {
        if let Some(table) = self.existing(key) {
            return Ok(table);
        }
        let materializer = self.materializer.read().clone();
        materializer
            .ok_or_else(|| Error::new(ErrorCode::Invalid, "table is not open on this shard"))?(
            key
        )
    }
    pub(crate) fn existing(&self, key: TableKey) -> Option<Table> {
        self.tables.read().get(&key).cloned()
    }
    pub(crate) fn set_materializer(&self, materializer: Arc<Materializer>) -> Result<()> {
        let mut slot = self.materializer.write();
        if slot.is_some() {
            return Err(Error::new(
                ErrorCode::Invalid,
                "table materializer already installed",
            ));
        }
        *slot = Some(materializer);
        Ok(())
    }
    pub(crate) fn quarantine(&self, pin: Protection) {
        self.quarantine.lock().push(pin);
    }
    pub fn tables(&self) -> Vec<(TableKey, Table)> {
        self.tables
            .read()
            .iter()
            .map(|(key, table)| (*key, table.clone()))
            .collect()
    }
    /// Called by the replay worker under the publication gate after draining
    /// live transactions. A compacted image can omit a formerly live key
    /// entirely, so applying its heads over the old trees would resurrect it.
    #[cfg(feature = "logging")]
    pub(crate) fn reset_accelerator(&self, worker: &mut sto::Worker) -> Result<()> {
        for table in self.tables.write().values_mut() {
            table.tree = worker
                .create_table(sto::TableConfig {
                    id: u64::from(table.log_id),
                })
                .map_err(engine)?;
        }
        Ok(())
    }
    pub fn protect(&self) -> Result<Protection> {
        self.protect_inner(false, false)
    }
    pub(crate) fn protect_participant(&self, origin: u32) -> Result<Protection> {
        // A local coordinator has already passed this gate and holds an
        // active permit. Making its own participant queue here would
        // prevent that coordinator from completing during the drain.
        #[cfg(feature = "logging")]
        let _enter = (origin != self.owner).then(|| self.coordinators.read());
        #[cfg(not(feature = "logging"))]
        let _ = origin;
        self.protect()
    }
    pub(crate) fn protect_coordinator(&self) -> Result<Protection> {
        #[cfg(feature = "logging")]
        let _enter = self.coordinators.read();
        self.protect_inner(false, true)
    }
    pub(crate) fn protect_coordinator_until(&self, deadline: Instant) -> Result<Protection> {
        #[cfg(feature = "logging")]
        let _enter = self
            .coordinators
            .try_read_until(deadline)
            .ok_or_else(|| Error::new(ErrorCode::Transport, "coordinator admission timed out"))?;
        self.health()?;
        self.protect_admitted(false, true, self.log.admit_until(deadline)?)
    }
    // Recovered intents have already passed routing admission. They may only
    // resolve their saved decision, never execute new reads/writes under this
    // protection. Pin them before publishing migration admission or a drain cut.
    pub(crate) fn protect_recovered(&self) -> Result<Protection> {
        self.protect_inner(true, false)
    }
    fn protect_inner(&self, recovered: bool, coordinator: bool) -> Result<Protection> {
        self.health()?;
        self.protect_admitted(recovered, coordinator, self.log.admit()?)
    }
    fn protect_admitted(
        &self,
        recovered: bool,
        coordinator: bool,
        permit: Box<dyn CommitPermit>,
    ) -> Result<Protection> {
        let pin = if !recovered {
            if let Some(membership) = self.membership.get() {
                membership.enter(self, coordinator)?
            } else {
                self.epochs.enter()
            }
        } else {
            self.epochs.enter()
        };
        let snapshot = if self.migration && !recovered {
            Some(
                runtime()
                    .node(self.owner)
                    .and_then(|node| node.admission_view())
                    .map_err(|status| admission_error(&*permit, status))?,
            )
        } else {
            None
        };
        Ok(Protection {
            fault: self.fault.clone(),
            permit,
            pin: Some(pin),
            ranges: self.ranges.clone(),
            snapshot,
            owner: self.owner,
        })
    }
    pub(crate) fn health(&self) -> Result<()> {
        // Don't hold the fence lock across a potentially blocking disk check.
        let fault = self.fault.read().clone();
        fault.map_or_else(|| self.log.health(), Err)
    }
    #[cfg(feature = "logging")]
    pub(crate) fn raft_status(&self) -> Option<raft_host::Status> {
        let mut status = self
            .raft
            .get()
            .map(raft_host::Host::status)
            .or_else(|| self.local.get()?.status().ok())?;
        // Keep role, installation progress and health from the same host
        // publication. Only the application and shard fences are independent.
        if status.failure.is_none() {
            status.failure = self.log.published_fault().map(str::to_owned).or_else(|| {
                self.fault
                    .read()
                    .as_ref()
                    .map(|fault| fault.message.clone())
            });
        }
        Some(status)
    }
    /// Published host and storage faults, including this shard's fence.
    /// Observing a replica must not queue behind a flush or checkpoint.
    pub fn replica_status(&self) -> ReplicaStatus {
        let mut observed = self.log.replica_status(self.owner);
        if let Some(fault) = &*self.fault.read() {
            observed.healthy = false;
            observed
                .stalled
                .get_or_insert_with(|| fault.message.clone());
        }
        observed
    }
    /// Fence admission and join participant workers. Owners of a standalone
    /// store should call this before shutting down its log and releasing the
    /// store. A worker can still hold a reference after sending its reply.
    pub fn shutdown(&self) {
        self.fence(Error::new(ErrorCode::Closed, "shard shutdown"));
        if let Some(Ok(service)) = self.participants.get() {
            service.shutdown();
        }
    }
    pub(crate) fn fence(&self, error: Error) {
        self.fault.write().get_or_insert(Error::new(
            ErrorCode::Unknown,
            format!("shard requires recovery: {error}"),
        ));
    }
    pub(crate) fn table_for_log(&self, id: u16) -> Result<Table> {
        self.tables
            .read()
            .values()
            .find(|table| table.log_id == id)
            .cloned()
            .ok_or_else(|| Error::new(ErrorCode::Invalid, "prepared table is not open"))
    }
    pub(crate) fn gateway_receipt(
        &self,
        request: &GatewayRequest,
        session: Option<sto_core::protocol::sessions::SessionKey>,
    ) -> Result<Option<GatewayResponse>> {
        self.health()?;
        if let Some(session) = session {
            return self.log.gateway_receipt_for(session, request);
        }
        if self.log.sessions().is_some() && sto_core::protocol::sessions::numbered(request.client) {
            return Err(Error::new(
                ErrorCode::SessionExpired,
                "session key required",
            ));
        }
        // Also recognizes receipts written by the preceding row-log format.
        if let Some(response) = self.log.gateway_receipt(request)? {
            return Ok(Some(response));
        }
        for entry in self.journal.entries()? {
            let Some(participant) = entry.participant else {
                continue;
            };
            let Some(receipt) = participant.receipt else {
                continue;
            };
            if receipt.request.client != request.client
                || receipt.request.sequence != request.sequence
            {
                continue;
            }
            if !receipt.matches(request) {
                return Err(Error::new(
                    ErrorCode::Invalid,
                    "gateway identity reused with different intent",
                ));
            }
            match participant.outcome {
                Some(sto_core::protocol::journal::Outcome::Commit) => {
                    return Ok(Some(receipt.response))
                }
                Some(sto_core::protocol::journal::Outcome::Abort) => (),
                None => {
                    return Err(Error::new(
                        ErrorCode::Unknown,
                        "gateway transaction needs decision recovery",
                    ))
                }
            }
        }
        Ok(None)
    }
}
impl Drop for Store {
    fn drop(&mut self) {
        if let Some(Ok(service)) = self.participants.get() {
            service.shutdown();
        }
    }
}

pub struct Protection {
    fault: Arc<RwLock<Option<Error>>>,
    permit: Box<dyn CommitPermit>,
    pin: Option<Pin>,
    ranges: Arc<mako_storage_api::range_lock::RangeLocks>,
    snapshot: Option<Arc<AdmissionSnapshot>>,
    owner: u32,
}
pub(crate) struct ScanSegment {
    pub lower: Vec<u8>,
    pub upper: Option<Vec<u8>>,
    pub route: Route,
}
impl Protection {
    pub(crate) fn close_history(&self, at: sto_core::clock::MakoTimestamp) -> Result<()> {
        self.permit.close_history(at)
    }

    pub(crate) fn historical(&mut self) {
        // Historical attempts can never vote. Routed attempts still need
        // their membership and range guards through the last page.
        self.permit.historical();
        if self.snapshot.is_none() {
            self.pin.take();
        }
    }

    fn routing_pin(&self) -> &Pin {
        self.pin.as_ref().expect("routed operation without epoch")
    }

    pub(crate) fn authority(&self) -> Option<u64> {
        self.permit.authority()
    }
    pub(crate) fn routing_version(&self) -> Option<u64> {
        self.snapshot.as_ref().map(|s| s.routing().version)
    }

    pub(crate) fn check(&self) -> Result<()> {
        if let Some(error) = self.fault.read().as_ref() {
            return Err(error.clone());
        }
        self.permit.check()
    }
    pub(crate) fn captured_route(&self, table: u64, coordinate: &[u8]) -> Result<Route> {
        let snapshot = self
            .snapshot
            .as_ref()
            .ok_or_else(|| Error::new(ErrorCode::Invalid, "no routing admission captured"))?;
        let route = snapshot.route(table, coordinate).map_err(shard_error)?;
        Ok(Route {
            owner: route.grant.owner,
            ownership_version: route.grant.ownership_version,
            snapshot_version: route.snapshot_version,
        })
    }
    pub(crate) fn segments(
        &self,
        table: u64,
        lower: &[u8],
        upper: Option<&[u8]>,
        reverse: bool,
    ) -> Result<Vec<ScanSegment>> {
        let snapshot = self
            .snapshot
            .as_ref()
            .ok_or_else(|| Error::new(ErrorCode::Invalid, "no routing admission captured"))?
            .routing();
        let mut segments = Vec::new();
        let mut push = |segment: mako_sharding::routing::ScanSegment<'_>| {
            segments.push(ScanSegment {
                lower: segment.lo.to_vec(),
                upper: segment.hi.map(<[u8]>::to_vec),
                route: Route {
                    owner: segment.grant.owner,
                    ownership_version: segment.grant.ownership_version,
                    snapshot_version: snapshot.version,
                },
            })
        };
        if reverse {
            let mut cursor = snapshot
                .reverse_segments(table, lower, upper)
                .map_err(shard_error)?;
            while let Some(segment) = cursor.next() {
                push(segment);
            }
        } else {
            let mut cursor = snapshot
                .segments(table, lower, upper)
                .map_err(shard_error)?;
            while let Some(segment) = cursor.next() {
                push(segment);
            }
        }
        Ok(segments)
    }
    fn route(&self, access: &Access) -> Result<Option<RoutedGrant>> {
        self.check()?;
        if access.table.table == crate::migration::CONTROL_TABLE.table {
            return Err(Error::new(ErrorCode::Invalid, "reserved control table"));
        }
        let governed = if self.snapshot.is_some() {
            self.coordinates(access)?;
            runtime()
                .catalog
                .read()
                .by_id(access.table.table)
                .is_some_and(|entry| entry.kind == mako_sharding::catalog::TableKind::Governed)
        } else {
            false
        };
        if let Some(route) = access.route {
            if route.owner != self.owner {
                return Err(Error::new(
                    ErrorCode::RouteChanged,
                    "request belongs to another shard",
                ));
            }
            Ok(governed.then_some(RoutedGrant {
                grant: Grant {
                    owner: route.owner,
                    ownership_version: route.ownership_version,
                },
                snapshot_version: route.snapshot_version,
            }))
        } else if governed {
            Err(Error::new(
                ErrorCode::RouteChanged,
                "routed admission is required",
            ))
        } else {
            Ok(None)
        }
    }
    fn coordinates(&self, access: &Access) -> Result<Coordinates> {
        let catalog = runtime().catalog.read();
        let entry = catalog
            .by_id(access.table.table)
            .ok_or_else(|| Error::new(ErrorCode::Invalid, "table is absent from catalog"))?;
        match entry.coordinates {
            Coordinates::Raw if access.table.warehouse != 0 => Err(Error::new(
                ErrorCode::Invalid,
                "warehouse supplied for raw table",
            )),
            Coordinates::Warehouse if access.table.warehouse == 0 => {
                Err(Error::new(ErrorCode::Invalid, "warehouse is required"))
            }
            coordinates => Ok(coordinates),
        }
    }
    pub fn point(&self, access: &Access, key: &[u8]) -> Result<()> {
        let route = self.route(access)?;
        if let (Some(snapshot), Some(route)) = (&self.snapshot, route) {
            let coordinate = match self.coordinates(access)? {
                Coordinates::Raw => key.to_vec(),
                Coordinates::Warehouse => warehouse_coordinate(access.table.warehouse).to_vec(),
            };
            check(snapshot.point(access.table.table, &coordinate, route))?;
            self.ranges
                .point(self.routing_pin(), access.table.table, &coordinate)?;
        }
        Ok(())
    }
    pub fn range(&self, access: &Access, lower: &Bound, upper: &Bound) -> Result<()> {
        let route = self.route(access)?;
        if let (Some(snapshot), Some(route)) = (&self.snapshot, route) {
            if self.coordinates(access)? == Coordinates::Warehouse {
                return self.point(access, &[]);
            }
            let lo = match lower {
                Bound::Unbounded => &[][..],
                Bound::Included(key) | Bound::Excluded(key) => key,
            };
            // Include the final key by authorizing it separately. No invented
            // byte successor is safe for arbitrary binary keys.
            let hi = match upper {
                Bound::Unbounded => None,
                Bound::Included(key) => {
                    check(snapshot.point(access.table.table, key, route))?;
                    self.ranges
                        .point(self.routing_pin(), access.table.table, key)?;
                    Some(key.as_slice())
                }
                Bound::Excluded(key) => Some(key.as_slice()),
            };
            if hi != Some(lo) {
                check(snapshot.range(access.table.table, lo, hi, route))?;
                self.ranges
                    .range(self.routing_pin(), access.table.table, lo, hi)?;
            } else {
                check(snapshot.point(access.table.table, lo, route))?;
                self.ranges
                    .point(self.routing_pin(), access.table.table, lo)?;
            }
        }
        Ok(())
    }
}

#[test]
fn recovering_admission_preserves_authority_errors() {
    struct Authority(Result<()>);
    impl CommitPermit for Authority {
        fn authority(&self) -> Option<u64> {
            Some(1)
        }
        fn check(&self) -> Result<()> {
            self.0.clone()
        }
    }
    let busy = admission_error(&Authority(Ok(())), Status::Retry);
    assert_eq!(busy.code, ErrorCode::Busy);
    assert_eq!(
        crate::gateway_protocol::read_error(busy).code,
        ErrorCode::Busy
    );
    let stale = Error::new(ErrorCode::RouteChanged, "replaced leader");
    assert_eq!(
        admission_error(&Authority(Err(stale.clone())), Status::Retry),
        stale
    );
    assert_eq!(
        admission_error(&(), Status::Retry),
        shard_error(Status::Retry)
    );
    assert_eq!(
        admission_error(&Authority(Ok(())), Status::Io),
        shard_error(Status::Io)
    );
}
