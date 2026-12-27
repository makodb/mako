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
};

pub fn engine(error: sto::Error) -> Error {
    let code = match error.kind {
        sto::ErrorKind::Conflict => ErrorCode::Conflict,
        sto::ErrorKind::Capacity => ErrorCode::Capacity,
        sto::ErrorKind::UnknownOutcome => ErrorCode::Unknown,
        sto::ErrorKind::CommittedFailure => ErrorCode::CommittedFailure,
        sto::ErrorKind::InvalidUse => ErrorCode::Invalid,
        sto::ErrorKind::Fatal => ErrorCode::Fatal,
        sto::ErrorKind::Corruption => ErrorCode::Corruption,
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
    quarantine: parking_lot::Mutex<BTreeMap<Option<TransactionId>, Vec<Protection>>>,
    materializer: RwLock<Option<Arc<Materializer>>>,
    pub(crate) read_views: crate::read_view::Views,
    // Storage epochs/generations may restart at the same values after reopen.
    pub(crate) snapshot_incarnation: u64,
    pub(crate) connections: crate::connection_lease::Connections,
    pub(crate) writer_claims: Arc<crate::writer_claims::Claims>,
}
type Materializer = dyn Fn(TableKey) -> Result<Table> + Send + Sync;
impl Store {
    /// Capture a relaxed read boundary without retaining a migration pin.
    pub fn read_snapshot(&self) -> Result<crate::wire::ReadSnapshot> {
        let protection = self.protect()?;
        let timestamp = sto_core::clock::distributed::global_distributed()
            .reserve()
            .map_err(|e| Error::new(ErrorCode::Capacity, e.to_string()))?;
        Ok(crate::wire::ReadSnapshot {
            timestamp,
            routing_version: protection.routing_version(),
        })
    }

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
            database,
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
            quarantine: parking_lot::Mutex::new(BTreeMap::new()),
            materializer: RwLock::new(None),
            read_views: crate::read_view::Views::new(owner)?,
            snapshot_incarnation: crate::receiver::fresh_lease()?,
            connections: crate::connection_lease::Connections::new(owner)?,
            writer_claims: Arc::new(crate::writer_claims::Claims::new(owner)?),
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
        self.quarantine.lock().entry(None).or_default().push(pin);
    }
    pub(crate) fn quarantine_transaction(&self, id: TransactionId, pin: Protection) {
        self.quarantine.lock().entry(Some(id)).or_default().push(pin);
    }
    /// Only after every frozen member confirms the saved terminal outcome.
    /// Panic/fault quarantines without an identity remain fenced separately.
    pub(crate) fn release_quarantine(&self, id: TransactionId) {
        let pins = self.quarantine.lock().remove(&Some(id));
        drop(pins);
    }
    pub fn tables(&self) -> Vec<(TableKey, Table)> {
        self.tables
            .read()
            .iter()
            .map(|(key, table)| (*key, table.clone()))
            .collect()
    }
    pub fn protect(&self) -> Result<Protection> {
        self.protect_inner(false, false)
    }
    pub(crate) fn protect_coordinator(&self) -> Result<Protection> {
        self.protect_inner(false, true)
    }
    // Recovered intents have already passed routing admission. They may only
    // resolve their saved decision, never execute new reads/writes under this
    // protection. Pin them before publishing migration admission or a drain cut.
    pub(crate) fn protect_recovered(&self) -> Result<Protection> {
        self.protect_inner(true, false)
    }
    fn protect_inner(&self, recovered: bool, coordinator: bool) -> Result<Protection> {
        self.health()?;
        let permit = self.log.admit()?;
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
                    .map_err(shard_error)?,
            )
        } else {
            None
        };
        Ok(Protection { shared: Arc::new(ProtectionState {
            fault: self.fault.clone(),
            permit,
            _pin: pin,
            ranges: self.ranges.clone(),
            snapshot,
            owner: self.owner,
        }) })
    }
    pub(crate) fn health(&self) -> Result<()> {
        self.fault
            .read()
            .clone()
            .map_or_else(|| self.log.health(), Err)
    }
    pub fn shutdown(&self) {
        self.fence(Error::new(ErrorCode::Closed, "shard shutdown"));
        self.read_views.clear();
        self.connections.clear();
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

    /// Retain the original log authority without its admission counter, routing
    /// view or epoch pin. A connection has no right to read rows through this.
    pub(crate) fn connection_authority(&self, protection: &Protection) -> Result<ConnectionAuthority> {
        protection.check()?;
        self.health()?;
        if protection.shared.owner != self.owner || !Arc::ptr_eq(&protection.shared.fault, &self.fault) {
            return Err(Error::new(ErrorCode::Invalid, "connection protection belongs to another store"));
        }
        let status = self.log.replica_status(self.owner);
        let term = protection.shared.permit.authority();
        if status.owner != self.owner || !status.leader
            || match term {
                // LocalLog also binds a term, without a replicated group.
                Some(term) => term != status.term,
                None => status.group.is_some() || status.term != 0,
            }
        {
            return Err(Error::new(ErrorCode::RouteChanged, "connection source authority changed"));
        }
        let authority = ConnectionAuthority {
            fault: self.fault.clone(),
            log: self.log.clone(),
            owner: self.owner,
            group: status.group,
            term,
        };
        authority.check()?;
        protection.check()?;
        Ok(authority)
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
    ) -> Result<Option<GatewayResponse>> {
        self.health()?;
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

/// Clones retain the original permit, routing view and epoch pin. They do not
/// perform fresh admission, including when cloned after an epoch cut.
#[derive(Clone)]
pub struct Protection {
    shared: Arc<ProtectionState>,
}
pub(crate) struct ConnectionAuthority {
    fault: Arc<RwLock<Option<Error>>>,
    log: Arc<dyn CommitLog>,
    owner: u32,
    group: Option<u64>,
    term: Option<u64>,
}
impl ConnectionAuthority {
    pub(crate) fn check(&self) -> Result<()> {
        if let Some(error) = self.fault.read().as_ref() {
            return Err(error.clone());
        }
        // replica_status.healthy is a nonblocking discovery hint and can be
        // false while the apply mutex is occupied. Use authoritative health.
        self.log.health()?;
        let status = self.log.replica_status(self.owner);
        if status.owner != self.owner || !status.leader || status.group != self.group
            || status.term != self.term.unwrap_or(0)
        {
            return Err(Error::new(ErrorCode::RouteChanged, "connection authority changed"));
        }
        Ok(())
    }
}
struct ProtectionState {
    fault: Arc<RwLock<Option<Error>>>,
    permit: Box<dyn CommitPermit>,
    _pin: Pin,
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
    pub(crate) fn authority(&self) -> Option<u64> {
        self.shared.permit.authority()
    }
    pub(crate) fn routing_version(&self) -> Option<u64> {
        self.shared.snapshot.as_ref().map(|s| s.routing().version)
    }

    pub(crate) fn check(&self) -> Result<()> {
        if let Some(error) = self.shared.fault.read().as_ref() {
            return Err(error.clone());
        }
        self.shared.permit.check()
    }
    pub(crate) fn captured_route(&self, table: u64, coordinate: &[u8]) -> Result<Route> {
        let snapshot = self.shared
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
        let snapshot = self.shared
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
        let governed = if self.shared.snapshot.is_some() {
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
            if route.owner != self.shared.owner {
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
        if let (Some(snapshot), Some(route)) = (&self.shared.snapshot, route) {
            let coordinate = match self.coordinates(access)? {
                Coordinates::Raw => key.to_vec(),
                Coordinates::Warehouse => warehouse_coordinate(access.table.warehouse).to_vec(),
            };
            check(snapshot.point(access.table.table, &coordinate, route))?;
            self.shared.ranges.point(&self.shared._pin, access.table.table, &coordinate)?;
        }
        Ok(())
    }
    pub fn range(&self, access: &Access, lower: &Bound, upper: &Bound) -> Result<()> {
        let route = self.route(access)?;
        if let (Some(snapshot), Some(route)) = (&self.shared.snapshot, route) {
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
                    self.shared.ranges.point(&self.shared._pin, access.table.table, key)?;
                    Some(key.as_slice())
                }
                Bound::Excluded(key) => Some(key.as_slice()),
            };
            if hi != Some(lo) {
                check(snapshot.range(access.table.table, lo, hi, route))?;
                self.shared.ranges.range(&self.shared._pin, access.table.table, lo, hi)?;
            } else {
                check(snapshot.point(access.table.table, lo, route))?;
                self.shared.ranges.point(&self.shared._pin, access.table.table, lo)?;
            }
        }
        Ok(())
    }
}

#[cfg(all(test, feature = "rocksdb-engine"))]
mod protection_tests {
    use super::*;

    #[test]
    fn cloned_reader_retains_the_original_epoch_after_transaction_quarantine_releases() {
        let path = tempfile::tempdir().unwrap().keep();
        eprintln!("shared protection fixture: {}", path.display());
        let store = Store::with_engine(
            0, false, Arc::new(MemoryLog::new(0)),
            mako_storage_rocksdb::database(&path, 0, true).unwrap(),
        ).unwrap();
        let transaction = store.protect().unwrap();
        let cut = store.epochs.cut().unwrap();
        let reader = transaction.clone();
        let after_cut = store.protect().unwrap();
        assert!(Arc::ptr_eq(&reader.shared, &transaction.shared));
        let id = TransactionId { coordinator: 0, worker: 0, incarnation: 1, attempt: 1 };
        store.quarantine_transaction(id, transaction);
        store.release_quarantine(id);
        assert!(!store.epochs.drained(cut).unwrap(), "the surviving reader must hold the old epoch");
        reader.check().unwrap();
        store.fence(Error::new(ErrorCode::Fatal, "test owner failure"));
        assert_eq!(reader.check().unwrap_err().code, ErrorCode::Unknown);
        drop(reader);
        assert!(store.epochs.drained(cut).unwrap(), "a post-cut admission cannot prolong the old epoch");
        drop(after_cut);
        drop(store);
        std::fs::remove_dir_all(path).unwrap();
    }
}
