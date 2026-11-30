use super::*;
use crate::storage::{CommitLog, CommitPermit};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use sto_core::protocol::{journal::Journal, read_lease::Origin, write_reservations::Scope};

fn capture(f: &Fixture, lease: u64) {
    f.op(
        lease,
        1,
        Action::CaptureScopedReadView {
            owner: 0,
            scope: Scope::new(1, b"a".to_vec()).unwrap(),
        },
    );
}
fn export(f: &Fixture, lease: u64, sequence: u64) -> ConnectionLeaseId {
    let Value::ConnectionLease(id) =
        f.op(lease, sequence, Action::ExportConnectionLease { owner: 0 })
    else {
        panic!("connection export")
    };
    id
}
fn call(f: &Fixture, id: ConnectionLeaseId, action: ConnectionLeaseAction) -> Result<()> {
    let Reply::ConnectionLease(reply) = f.call(Message::ConnectionLease(ConnectionLeaseRequest {
        id,
        action,
    })) else {
        panic!("connection response")
    };
    assert_eq!(reply.id, id);
    reply.result
}
fn completed(f: &Fixture, nonce: u64) -> ConnectionLeaseId {
    let lease = f.open(nonce);
    capture(f, lease);
    let id = export(f, lease, 2);
    f.op(lease, 3, Action::Abort);
    call(f, id, ConnectionLeaseAction::Check).unwrap();
    id
}

#[test]
fn connection_membership_activates_only_after_original_physical_completion() {
    for outcome in [Outcome::Abort, Outcome::Commit] {
        let f = Fixture::new();
        let lease = f.open(47);
        capture(&f, lease);
        let id = export(&f, lease, 2);
        assert_eq!(
            export(&f, lease, 3),
            id,
            "reply loss must not allocate another lease"
        );
        assert_eq!(f.store.writer_claims.connection_count(), 1);
        assert_eq!(
            call(&f, id, ConnectionLeaseAction::Check).unwrap_err().code,
            ErrorCode::Busy
        );
        call(&f, id, ConnectionLeaseAction::Renew).unwrap();
        let wrong = Origin {
            transaction: TransactionId {
                coordinator: 0,
                worker: 0,
                incarnation: 48,
                attempt: 1,
            },
            participant_lease: lease,
            term: 0,
        };
        assert_eq!(
            f.store
                .connections
                .complete(id, wrong, outcome)
                .unwrap_err()
                .code,
            ErrorCode::Conflict
        );
        f.complete(47, lease, outcome, || {
            assert_eq!(
                call(&f, id, ConnectionLeaseAction::Check).unwrap_err().code,
                ErrorCode::Busy
            );
        });
        call(&f, id, ConnectionLeaseAction::Check).unwrap();
        assert_eq!(f.store.writer_claims.reader_count(), 0);
        assert_eq!(f.store.writer_claims.connection_count(), 1);
        let cut = f.store.epochs.cut().unwrap();
        assert!(f.store.epochs.drained(cut).unwrap());
        call(&f, id, ConnectionLeaseAction::Close).unwrap();
        assert_eq!(f.store.writer_claims.connection_count(), 0);
        f.cleanup();
    }
}

#[test]
fn connection_export_requires_successful_scoped_capture_on_its_physical_owner() {
    for first in [Action::Begin, Action::CaptureReadView { owner: 0 }] {
        let f = Fixture::new();
        let lease = f.open(47);
        f.op(lease, 1, first);
        let result = scoped::raw(&f, lease, 2, Action::ExportConnectionLease { owner: 0 });
        assert_eq!(result.unwrap_err().code, ErrorCode::Invalid);
        assert_eq!(f.store.writer_claims.connection_count(), 0);
        f.cleanup();
    }
    let f = Fixture::new();
    let lease = f.open(47);
    capture(&f, lease);
    assert_eq!(
        scoped::raw(&f, lease, 2, Action::ExportConnectionLease { owner: 1 })
            .unwrap_err()
            .code,
        ErrorCode::Invalid
    );
    assert_eq!(f.store.writer_claims.connection_count(), 0);
    assert_eq!(f.store.writer_claims.reader_count(), 0);
    f.cleanup();
}

#[test]
fn closed_or_expired_connection_exports_cannot_be_reactivated() {
    for expire in [false, true] {
        let f = Fixture::new();
        let lease = f.open(47);
        capture(&f, lease);
        let id = export(&f, lease, 2);
        if expire {
            f.store
                .connections
                .elapse(crate::connection_lease::LEASE_MILLIS + 1);
            f.store.connections.sweep().unwrap();
        } else {
            call(&f, id, ConnectionLeaseAction::Close).unwrap();
        }
        assert!(call(&f, id, ConnectionLeaseAction::Check).is_err());
        assert!(call(&f, id, ConnectionLeaseAction::Renew).is_err());
        assert!(scoped::raw(&f, lease, 3, Action::ExportConnectionLease { owner: 0 }).is_err());
        assert_eq!(f.store.writer_claims.connection_count(), 0);
        assert_eq!(f.store.writer_claims.reader_count(), 0);
        let next = completed(&f, 48);
        assert!(next.serial > id.serial);
        call(&f, id, ConnectionLeaseAction::Close).unwrap();
        call(&f, next, ConnectionLeaseAction::Check).unwrap();
        call(&f, next, ConnectionLeaseAction::Close).unwrap();
        f.cleanup();
    }
}

#[test]
fn connection_and_read_view_capabilities_have_distinct_identity_domains() {
    let f = Fixture::new();
    let lease = f.open(47);
    capture(&f, lease);
    let connection = export(&f, lease, 2);
    let Value::OwnedReadView(view) = f.op(lease, 3, Action::ExportReadView { owner: 0 }) else {
        panic!("view")
    };
    f.op(lease, 4, Action::Abort);
    assert_ne!(connection.incarnation, view.incarnation);
    let wrong_connection = ConnectionLeaseId {
        owner: view.owner,
        incarnation: view.incarnation,
        serial: view.serial,
    };
    let wrong_view = Id {
        owner: connection.owner,
        incarnation: connection.incarnation,
        serial: connection.serial,
    };
    for action in [
        ConnectionLeaseAction::Check,
        ConnectionLeaseAction::Renew,
        ConnectionLeaseAction::Close,
    ] {
        assert!(call(&f, wrong_connection, action).is_err());
    }
    for action in [
        ReadViewAction::Check,
        ReadViewAction::Renew,
        ReadViewAction::Close,
    ] {
        assert!(f.view(wrong_view, action).is_err());
    }
    call(&f, connection, ConnectionLeaseAction::Check).unwrap();
    f.view(view, ReadViewAction::Check).unwrap();
    call(&f, connection, ConnectionLeaseAction::Close).unwrap();
    assert_eq!(f.store.writer_claims.reader_count(), 1);
    f.view(view, ReadViewAction::Close).unwrap();
    assert_eq!(f.store.writer_claims.reader_count(), 0);
    f.cleanup();
}

#[test]
fn recovery_fences_connections_and_waits_for_borrowed_membership() {
    for expire in [false, true] {
        let f = Fixture::new();
        let id = completed(&f, 47);
        let borrowed = f.store.connections.get(id).unwrap();
        if expire {
            f.store
                .connections
                .elapse(crate::connection_lease::LEASE_MILLIS + 1);
            f.store.connections.sweep().unwrap();
        } else {
            call(&f, id, ConnectionLeaseAction::Close).unwrap();
        }
        assert_eq!(f.store.writer_claims.connection_count(), 1);
        f.store.writer_claims.begin_recovery().unwrap();
        f.store.connections.clear();
        assert_eq!(
            f.store.writer_claims.finish_recovery().unwrap_err().code,
            ErrorCode::Busy
        );
        drop(borrowed);
        f.store.writer_claims.finish_recovery().unwrap();
        assert_eq!(f.store.writer_claims.connection_count(), 0);
        assert!(call(&f, id, ConnectionLeaseAction::Renew).is_err());
        let next = completed(&f, 48);
        assert_ne!(id, next);
        call(&f, next, ConnectionLeaseAction::Close).unwrap();
        f.cleanup();
    }
}

#[test]
fn connection_capacity_releases_only_its_own_membership_slot() {
    let f = Fixture::new();
    let mut ids = Vec::new();
    for i in 0..sto_core::protocol::read_lease::MAX_READ_LEASES {
        ids.push(completed(&f, 100 + i as u64));
    }
    let lease = f.open(1000);
    capture(&f, lease);
    assert_eq!(
        scoped::raw(&f, lease, 2, Action::ExportConnectionLease { owner: 0 })
            .unwrap_err()
            .code,
        ErrorCode::Capacity
    );
    assert_eq!(f.store.writer_claims.connection_count(), ids.len());
    call(&f, ids[0], ConnectionLeaseAction::Close).unwrap();
    let next = completed(&f, 1001);
    assert!(next.serial > ids.last().unwrap().serial);
    for id in ids {
        call(&f, id, ConnectionLeaseAction::Close).unwrap();
    }
    call(&f, next, ConnectionLeaseAction::Check).unwrap();
    call(&f, next, ConnectionLeaseAction::Close).unwrap();
    f.cleanup();
}

struct AuthorityState {
    term: AtomicU64,
    group: AtomicU64,
    leader: AtomicBool,
    healthy: AtomicBool,
    active: AtomicUsize,
    bound: AtomicBool,
}
impl Default for AuthorityState {
    fn default() -> Self {
        Self {
            term: AtomicU64::new(10),
            group: AtomicU64::new(9),
            leader: AtomicBool::new(true),
            healthy: AtomicBool::new(true),
            active: AtomicUsize::new(0),
            bound: AtomicBool::new(true),
        }
    }
}
struct Log {
    journal: MemoryLog,
    state: Arc<AuthorityState>,
}
impl Journal for Log {
    fn durable(&self) -> bool {
        false
    }
    fn apply(&self, record: &Record) -> Result<journal::Entry> {
        self.journal.apply(record)
    }
    fn lookup(&self, id: TransactionId) -> Result<Option<journal::Entry>> {
        self.journal.lookup(id)
    }
    fn entries(&self) -> Result<Vec<journal::Entry>> {
        self.journal.entries()
    }
}
impl CommitLog for Log {
    fn health(&self) -> Result<()> {
        if self.state.healthy.load(Ordering::Acquire) {
            Ok(())
        } else {
            Err(Error::new(ErrorCode::Fatal, "test log lost authority"))
        }
    }
    fn replica_status(&self, owner: u32) -> ReplicaStatus {
        ReplicaStatus {
            owner,
            group: Some(self.state.group.load(Ordering::Acquire)),
            term: self.state.term.load(Ordering::Acquire),
            leader: self.state.leader.load(Ordering::Acquire),
            healthy: false,
            durable_receipts: false,
        }
    }
    fn admit(&self) -> Result<Box<dyn CommitPermit>> {
        self.health()?;
        let permit = Permit {
            state: self.state.clone(),
            term: self.state.term.load(Ordering::Acquire),
        };
        self.state.active.fetch_add(1, Ordering::AcqRel);
        permit.check()?;
        Ok(Box::new(permit))
    }
    fn append(&self, _: &[u8], _: sto_core::clock::distributed::CommitTime) -> Result<()> {
        Ok(())
    }
}
struct Permit {
    state: Arc<AuthorityState>,
    term: u64,
}
impl CommitPermit for Permit {
    fn authority(&self) -> Option<u64> {
        self.state
            .bound
            .load(Ordering::Acquire)
            .then_some(self.term)
    }
    fn check(&self) -> Result<()> {
        if self.state.healthy.load(Ordering::Acquire)
            && self.state.leader.load(Ordering::Acquire)
            && self.state.term.load(Ordering::Acquire) == self.term
        {
            Ok(())
        } else {
            Err(Error::new(
                ErrorCode::RouteChanged,
                "test permit authority lost",
            ))
        }
    }
}
impl Drop for Permit {
    fn drop(&mut self) {
        self.state.active.fetch_sub(1, Ordering::AcqRel);
    }
}

#[test]
fn idle_connection_releases_log_and_epoch_pins_and_fences_lost_authority() {
    for loss in 0..4 {
        let state = Arc::new(AuthorityState::default());
        let f = Fixture::with_log(Arc::new(Log {
            journal: MemoryLog::new(0),
            state: state.clone(),
        }));
        let id = completed(&f, 47);
        assert_eq!(
            state.active.load(Ordering::Acquire),
            0,
            "idle membership retains no CommitPermit"
        );
        assert!(f
            .store
            .epochs
            .drained(f.store.epochs.cut().unwrap())
            .unwrap());
        call(&f, id, ConnectionLeaseAction::Renew).unwrap();
        match loss {
            0 => state.leader.store(false, Ordering::Release),
            1 => state.term.store(11, Ordering::Release),
            2 => state.group.store(12, Ordering::Release),
            _ => state.healthy.store(false, Ordering::Release),
        }
        assert!(call(&f, id, ConnectionLeaseAction::Check).is_err());
        assert!(call(&f, id, ConnectionLeaseAction::Renew).is_err());
        call(&f, id, ConnectionLeaseAction::Close).unwrap();
        assert_eq!(f.store.writer_claims.connection_count(), 0);
        f.cleanup();
    }
}

#[test]
fn store_fault_fences_connection_but_does_not_prevent_release() {
    let f = Fixture::new();
    let id = completed(&f, 47);
    f.store.fence(Error::new(
        ErrorCode::Unknown,
        "test unresolved storage failure",
    ));
    assert!(call(&f, id, ConnectionLeaseAction::Check).is_err());
    assert!(call(&f, id, ConnectionLeaseAction::Renew).is_err());
    call(&f, id, ConnectionLeaseAction::Close).unwrap();
    assert_eq!(f.store.writer_claims.connection_count(), 0);
    f.cleanup();
}

#[test]
fn replicated_connection_requires_the_original_permits_authority_stamp() {
    let state = Arc::new(AuthorityState::default());
    state.bound.store(false, Ordering::Release);
    let f = Fixture::with_log(Arc::new(Log {
        journal: MemoryLog::new(0),
        state,
    }));
    let lease = f.open(47);
    capture(&f, lease);
    assert_eq!(
        scoped::raw(&f, lease, 2, Action::ExportConnectionLease { owner: 0 })
            .unwrap_err()
            .code,
        ErrorCode::RouteChanged
    );
    assert_eq!(f.store.writer_claims.connection_count(), 0);
    assert_eq!(f.store.writer_claims.reader_count(), 0);
    f.cleanup();
}
