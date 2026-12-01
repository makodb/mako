use super::*;
use sto_core::protocol::reader_exclusion::{Exclusion, Registry as ReaderRegistry};

fn origin(worker: u32) -> Origin {
    Origin {
        transaction: TransactionId {
            coordinator: 0,
            worker,
            incarnation: 81,
            attempt: 1,
        },
        participant_lease: 91 + u64::from(worker),
        term: 0,
    }
}

#[test]
fn pending_exclusion_cannot_lock_prepare_or_cancel_before_physical_abort() {
    let disk = Disk::new();
    let node = Node::open(&disk.0, 0, true);
    node.service.recover().unwrap();
    let claims = &node.store.writer_claims;
    let protection = node.store.protect().unwrap();
    let c = claim(Mode::Reserved);
    let reader = claims
        .capture_reader(origin(2), &c.scope, &protection)
        .unwrap();
    let Acquisition::Granted(id) = claims.acquire(origin(1), &c, &protection).unwrap() else {
        panic!("Reserved writer");
    };
    let Exclusion::Pending(gate) = claims
        .registry
        .lock()
        .readers
        .request(origin(1), c.scope.clone(), None, true, true)
        .unwrap()
    else {
        panic!("pending exclusion");
    };
    let held = Held {
        id,
        claim: c.clone(),
        promotion_pending: false,
        exclusion: Some(gate),
        exclusion_source: None, exclusion_alias: None,
        connection_exclusion: None,
        connection_source: None,
    };
    assert_eq!(
        claims
            .before_lock(&held, origin(1), &protection)
            .unwrap_err()
            .code,
        ErrorCode::Busy
    );
    assert_eq!(
        claims
            .prepare(&held, origin(1), &protection)
            .unwrap_err()
            .code,
        ErrorCode::Busy
    );
    assert!(claims.cancel(&held, origin(1), true).is_err());
    assert_eq!(claims.registry.lock().writers.len(), 1);
    assert_eq!(claims.registry.lock().readers.gate_count(), 1);
    assert_eq!(
        claims
            .capture_reader(origin(3), &c.scope, &protection)
            .err()
            .unwrap()
            .code,
        ErrorCode::Busy
    );
    reader.check(&protection).unwrap();
    drop(reader);
    assert_eq!(
        claims
            .registry
            .lock()
            .readers
            .advance(gate, origin(1), true, true)
            .unwrap(),
        Exclusion::Granted(gate)
    );
    claims.before_lock(&held, origin(1), &protection).unwrap();
    claims.prepare(&held, origin(1), &protection).unwrap();
    claims.prepare(&held, origin(1), &protection).unwrap();
    assert_eq!(
        claims
            .registry
            .lock()
            .readers
            .state(gate, origin(1))
            .unwrap()
            .phase,
        Phase::Prepared
    );
    // Authority reentry retains the same frozen ownership, including the gate.
    claims.begin_recovery().unwrap();
    let restored = claims.restore(origin(1), c.clone(), true, false).unwrap();
    assert_eq!(restored.id, held.id);
    assert_eq!(restored.exclusion, held.exclusion);
    claims.finish_recovery().unwrap();
    assert_eq!(
        claims
            .capture_reader(origin(3), &c.scope, &protection)
            .err()
            .unwrap()
            .code,
        ErrorCode::Busy
    );
    claims.finish(&restored, origin(1)).unwrap();
    assert!(claims.registry.lock().writers.is_empty());
    assert_eq!(claims.registry.lock().readers.gate_count(), 0);
    claims
        .capture_reader(origin(3), &c.scope, &protection)
        .unwrap();
}

#[test]
fn exclusion_restore_capacity_failure_keeps_all_admission_closed() {
    let disk = Disk::new();
    let node = Node::open(&disk.0, 0, true);
    node.service.recover().unwrap();
    let claims = &node.store.writer_claims;
    let protection = node.store.protect().unwrap();
    claims.registry.lock().readers = ReaderRegistry::new(0, 900, 1, 1).unwrap();
    claims.begin_recovery().unwrap();
    let mut other = claim(Mode::Reserved);
    other.scope =
        sto_core::protocol::write_reservations::Scope::new(1, b"other/".to_vec()).unwrap();
    claims.restore(origin(3), other, true, false).unwrap();
    assert_eq!(
        claims
            .restore(origin(1), claim(Mode::Reserved), true, false)
            .err()
            .unwrap()
            .code,
        ErrorCode::Capacity
    );
    assert_eq!(claims.registry.lock().writers.len(), 2);
    assert!(claims.finish_recovery().is_err());
    assert!(claims
        .capture_reader(origin(2), &claim(Mode::Shared).scope, &protection)
        .is_err());
    assert!(claims
        .acquire(origin(2), &claim(Mode::Shared), &protection)
        .is_err());
}

#[test]
fn exclusion_restore_rejects_shared_writer_without_opening_recovery() {
    let claims = Claims::new(0).unwrap();
    assert_eq!(
        claims
            .restore(origin(1), claim(Mode::Shared), true, false)
            .err()
            .unwrap()
            .code,
        ErrorCode::Invalid
    );
    assert!(claims.registry.lock().writers.is_empty());
    assert!(claims.finish_recovery().is_err());
}

#[test]
fn wrong_completion_identity_keeps_exclusion_and_fences_admission() {
    let disk = Disk::new();
    let node = Node::open(&disk.0, 0, true);
    node.service.recover().unwrap();
    let claims = &node.store.writer_claims;
    let protection = node.store.protect().unwrap();
    claims.begin_recovery().unwrap();
    let held = claims
        .restore(origin(1), claim(Mode::Reserved), true, false)
        .unwrap();
    claims.finish_recovery().unwrap();
    assert!(claims.finish(&held, origin(2)).is_err());
    assert_eq!(claims.registry.lock().writers.len(), 1);
    assert_eq!(claims.registry.lock().readers.gate_count(), 1);
    assert!(claims
        .capture_reader(origin(2), &held.claim.scope, &protection)
        .is_err());
    // Exact physical cleanup remains possible after the admission failure.
    claims.finish(&held, origin(1)).unwrap();
    assert!(claims.registry.lock().writers.is_empty());
    assert_eq!(claims.registry.lock().readers.gate_count(), 0);
    assert!(claims.finish_recovery().is_err());
}

#[path = "durable_connection_exclusion_tests.rs"]
mod connections;
