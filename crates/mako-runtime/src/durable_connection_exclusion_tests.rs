use super::*;
use sto_core::protocol::reader_exclusion::Admission as ExclusionAdmission;

fn actual_gate(claims: &Claims, protection: &Protection) -> Held {
    let c = claim(Mode::Reserved);
    let Acquisition::Granted(id) = claims.acquire(origin(1), &c, protection).unwrap() else {
        panic!("Reserved writer");
    };
    let mut held = Held {
        id,
        claim: c,
        promotion_pending: false,
        exclusion: None,
        exclusion_source: None, exclusion_alias: None,
        connection_exclusion: None,
        connection_source: None,
    };
    assert_eq!(
        claims
            .exclude(&mut held, origin(1), None, None, protection)
            .unwrap(),
        ExclusionAdmission::Granted
    );
    held
}
fn both_gates(claims: &Claims, protection: &Protection) -> Held {
    let mut held = actual_gate(claims, protection);
    assert_eq!(
        claims
            .exclude_connections(&mut held, origin(1), None, None, protection)
            .unwrap(),
        ExclusionAdmission::Granted
    );
    held
}
fn phases(claims: &Claims, held: &Held) -> (Phase, Phase) {
    let state = claims.registry.lock();
    (
        state
            .readers
            .state(held.exclusion.unwrap(), origin(1))
            .unwrap()
            .phase,
        state
            .connections
            .state(held.connection_exclusion.unwrap(), origin(1))
            .unwrap()
            .phase,
    )
}

#[test]
fn pending_connection_prepare_does_not_freeze_either_gate_and_prepared_gates_do_not_expire() {
    let disk = Disk::new();
    let node = Node::open(&disk.0, 0, true);
    node.service.recover().unwrap();
    let claims = &node.store.writer_claims;
    let protection = node.store.protect().unwrap();
    let reader = claims
        .capture_reader(origin(2), &claim(Mode::Shared).scope, &protection)
        .unwrap();
    let connection = claims
        .capture_connection(origin(2), &reader, &protection)
        .unwrap();
    drop(reader);
    let mut held = actual_gate(claims, &protection);
    assert_eq!(
        claims
            .exclude_connections(&mut held, origin(1), None, None, &protection)
            .unwrap(),
        ExclusionAdmission::Pending
    );
    assert_eq!(
        claims
            .prepare(&held, origin(1), &protection)
            .unwrap_err()
            .code,
        ErrorCode::Busy
    );
    assert_eq!(
        claims
            .before_lock(&held, origin(1), &protection)
            .unwrap_err()
            .code,
        ErrorCode::Busy
    );
    assert!(claims.cancel(&held, origin(1), true).is_err());
    assert_eq!(phases(claims, &held), (Phase::Active, Phase::Active));
    assert!(claims.registry.lock().failure.is_none());
    connection.check().unwrap();
    drop(connection);
    assert_eq!(
        claims
            .exclude_connections(&mut held, origin(1), None, None, &protection)
            .unwrap(),
        ExclusionAdmission::Granted
    );
    claims.before_lock(&held, origin(1), &protection).unwrap();
    claims.prepare(&held, origin(1), &protection).unwrap();
    claims.prepare(&held, origin(1), &protection).unwrap();
    assert_eq!(phases(claims, &held), (Phase::Prepared, Phase::Prepared));
    assert!(!claims
        .registry
        .lock()
        .writers
        .expire(held.id, origin(1), u64::MAX, true)
        .unwrap());
    assert_eq!(phases(claims, &held), (Phase::Prepared, Phase::Prepared));
    claims.finish(&held, origin(1)).unwrap();
    let state = claims.registry.lock();
    assert!(state.writers.is_empty());
    assert_eq!(
        (state.readers.gate_count(), state.connections.gate_count()),
        (0, 0)
    );
}

#[test]
fn failed_writer_prepare_does_not_freeze_gates_or_fence_unrelated_admission() {
    let disk = Disk::new();
    let node = Node::open(&disk.0, 0, true);
    node.service.recover().unwrap();
    let claims = &node.store.writer_claims;
    let protection = node.store.protect().unwrap();
    let held = both_gates(claims, &protection);
    claims
        .registry
        .lock()
        .writers
        .uncertain(held.id, origin(1))
        .unwrap();
    assert!(claims.prepare(&held, origin(1), &protection).is_err());
    assert_eq!(phases(claims, &held), (Phase::Active, Phase::Active));
    assert!(claims.registry.lock().failure.is_none());
    let other = sto_core::protocol::write_reservations::Scope::new(1, b"other/".to_vec()).unwrap();
    claims
        .capture_reader(origin(2), &other, &protection)
        .unwrap();
    claims.finish(&held, origin(1)).unwrap();
}

#[test]
fn failure_after_writer_freeze_fences_all_admission_and_keeps_both_gate_identities() {
    let disk = Disk::new();
    let node = Node::open(&disk.0, 0, true);
    node.service.recover().unwrap();
    let claims = &node.store.writer_claims;
    let protection = node.store.protect().unwrap();
    let held = both_gates(claims, &protection);
    // Simulate a domain refusing the freeze after preflight has checked its
    // identity. No caller may observe partially frozen ownership as ready.
    claims.registry.lock().connections.begin_recovery().unwrap();
    assert!(claims.prepare(&held, origin(1), &protection).is_err());
    assert_eq!(phases(claims, &held), (Phase::Prepared, Phase::Active));
    assert!(claims.registry.lock().failure.is_some());
    assert!(claims
        .acquire(origin(2), &claim(Mode::Shared), &protection)
        .is_err());
    assert!(claims
        .capture_reader(origin(2), &held.claim.scope, &protection)
        .is_err());
    claims.finish(&held, origin(1)).unwrap();
    assert!(claims.finish_recovery().is_err());
}

#[test]
fn connection_restore_capacity_failure_keeps_all_domains_closed() {
    let disk = Disk::new();
    let node = Node::open(&disk.0, 0, true);
    node.service.recover().unwrap();
    let claims = &node.store.writer_claims;
    let protection = node.store.protect().unwrap();
    let reader = claims
        .capture_reader(origin(9), &claim(Mode::Shared).scope, &protection)
        .unwrap();
    claims.registry.lock().connections = ReaderRegistry::new(0, 991, 1, 1).unwrap();
    claims.begin_recovery().unwrap();
    let other = Claim {
        mode: Mode::Reserved,
        scope: sto_core::protocol::write_reservations::Scope::new(1, b"other/".to_vec()).unwrap(),
    };
    claims.restore(origin(3), other, true, true).unwrap();
    assert_eq!(
        claims
            .restore(origin(1), claim(Mode::Reserved), true, true)
            .err()
            .unwrap()
            .code,
        ErrorCode::Capacity
    );
    {
        let state = claims.registry.lock();
        assert_eq!(state.writers.len(), 2);
        assert_eq!(state.readers.gate_count(), 2);
        assert_eq!(state.connections.gate_count(), 1);
    }
    assert!(claims.finish_recovery().is_err());
    assert!(claims
        .acquire(origin(2), &claim(Mode::Shared), &protection)
        .is_err());
    assert!(claims
        .capture_reader(origin(2), &claim(Mode::Shared).scope, &protection)
        .is_err());
    assert!(claims
        .capture_connection(origin(9), &reader, &protection)
        .is_err());
    drop(reader);
    assert!(claims.finish_recovery().is_err());
}

#[test]
fn malformed_connection_restore_rejects_missing_reader_or_reserved_writer() {
    for (mode, readers) in [(Mode::Reserved, false), (Mode::Shared, true)] {
        let claims = Claims::new(0).unwrap();
        assert_eq!(
            claims
                .restore(origin(1), claim(mode), readers, true)
                .err()
                .unwrap()
                .code,
            ErrorCode::Invalid
        );
        assert!(claims.registry.lock().writers.is_empty());
        assert!(claims.finish_recovery().is_err());
    }
}

#[test]
fn wrong_connection_gate_cannot_partially_release_writer_and_reader_ownership() {
    let claims = Claims::new(0).unwrap();
    let mut held = claims
        .restore(origin(1), claim(Mode::Reserved), true, true)
        .unwrap();
    let other = Claim {
        mode: Mode::Reserved,
        scope: sto_core::protocol::write_reservations::Scope::new(1, b"other/".to_vec()).unwrap(),
    };
    let foreign = claims.restore(origin(2), other, true, true).unwrap();
    claims.finish_recovery().unwrap();
    let original = held.connection_exclusion;
    held.connection_exclusion = foreign.connection_exclusion;
    assert!(claims.finish(&held, origin(1)).is_err());
    {
        let state = claims.registry.lock();
        assert_eq!(state.writers.len(), 2);
        assert_eq!(
            (state.readers.gate_count(), state.connections.gate_count()),
            (2, 2)
        );
    }
    held.connection_exclusion = original;
    claims.finish(&held, origin(1)).unwrap();
    claims.finish(&foreign, origin(2)).unwrap();
    assert!(claims.finish_recovery().is_err());
}

#[test]
fn connection_capacity_retains_actual_gate_and_retries_after_other_scope_finishes() {
    let disk = Disk::new();
    let node = Node::open(&disk.0, 0, true);
    node.service.recover().unwrap();
    let claims = &node.store.writer_claims;
    let protection = node.store.protect().unwrap();
    claims.registry.lock().connections = ReaderRegistry::new(0, 992, 1, 1).unwrap();
    claims.begin_recovery().unwrap();
    let other = Claim {
        mode: Mode::Reserved,
        scope: sto_core::protocol::write_reservations::Scope::new(1, b"other/".to_vec()).unwrap(),
    };
    let foreign = claims.restore(origin(3), other, true, true).unwrap();
    claims.finish_recovery().unwrap();
    let mut held = actual_gate(claims, &protection);
    let reader_gate = held.exclusion;
    assert_eq!(
        claims
            .exclude_connections(&mut held, origin(1), None, None, &protection)
            .unwrap(),
        ExclusionAdmission::Capacity
    );
    assert_eq!(held.exclusion, reader_gate);
    assert!(held.connection_exclusion.is_none());
    assert!(claims.registry.lock().failure.is_none());
    assert_eq!(
        claims
            .capture_reader(origin(2), &held.claim.scope, &protection)
            .err()
            .unwrap()
            .code,
        ErrorCode::Busy
    );
    assert!(claims.cancel(&held, origin(1), true).is_err());
    claims.finish(&foreign, origin(3)).unwrap();
    assert_eq!(
        claims
            .exclude_connections(&mut held, origin(1), None, None, &protection)
            .unwrap(),
        ExclusionAdmission::Granted
    );
    assert_eq!(held.exclusion, reader_gate);
    claims.prepare(&held, origin(1), &protection).unwrap();
    claims.finish(&held, origin(1)).unwrap();
}
