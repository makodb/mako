#![cfg(feature = "protocol")]
use sto_core::protocol::{
    journal::TransactionId,
    read_lease::Origin,
    wire::ErrorCode,
    write_reservations::{Acquisition, Id, Mode, Registry, Scope, MAX_WRITER_CLAIMS},
};

fn origin(attempt: u64) -> Origin {
    Origin {
        transaction: TransactionId {
            coordinator: 1,
            worker: 2,
            incarnation: 3,
            attempt,
        },
        participant_lease: 5,
        term: 0,
    }
}
fn scope(prefix: &[u8]) -> Scope {
    Scope::new(1, prefix.to_vec()).unwrap()
}
fn registry(capacity: usize) -> Registry {
    let mut registry = Registry::new(0, 7, capacity).unwrap();
    registry.finish_recovery().unwrap();
    registry
}
fn granted(result: Acquisition) -> Id {
    match result {
        Acquisition::Granted(id) => id,
        other => panic!("claim was not granted: {other:?}"),
    }
}

#[test]
fn shared_writers_coexist_and_reserved_writers_exclude_every_overlapping_scope() {
    let mut r = registry(8);
    let a = granted(
        r.acquire(origin(1), scope(b"db/a"), Mode::Shared, 0, 100, true)
            .unwrap(),
    );
    let b = granted(
        r.acquire(origin(2), scope(b"db/a"), Mode::Shared, 0, 100, true)
            .unwrap(),
    );
    for prefix in [b"".as_slice(), b"db/", b"db/a", b"db/a/child"] {
        assert_eq!(
            r.acquire(origin(3), scope(prefix), Mode::Reserved, 0, 100, true)
                .unwrap(),
            Acquisition::Conflict
        );
    }
    let separate = granted(
        r.acquire(origin(3), scope(b"db/b"), Mode::Reserved, 0, 100, true)
            .unwrap(),
    );
    let other_table = granted(
        r.acquire(
            origin(4),
            Scope::new(2, vec![]).unwrap(),
            Mode::Reserved,
            0,
            100,
            true,
        )
        .unwrap(),
    );
    assert!(r.finish(b, origin(2), true).unwrap());
    assert_eq!(
        granted(
            r.acquire(origin(1), scope(b"db/a"), Mode::Reserved, 1, 100, true)
                .unwrap()
        ),
        a
    );
    // Repetition as an ordinary writer cannot shed its existing reservation.
    assert_eq!(
        granted(
            r.acquire(origin(1), scope(b"db/a"), Mode::Shared, 2, 1, true)
                .unwrap()
        ),
        a
    );
    assert_eq!(
        r.acquire(origin(2), scope(b"db/a"), Mode::Shared, 2, 100, true)
            .unwrap(),
        Acquisition::Conflict
    );
    assert!(r.finish(a, origin(1), true).unwrap());
    granted(
        r.acquire(origin(2), scope(b"db/a"), Mode::Reserved, 3, 100, true)
            .unwrap(),
    );
    assert!(r.finish(separate, origin(3), true).unwrap());
    assert!(r.finish(other_table, origin(4), true).unwrap());
}

#[test]
fn failed_upgrade_preserves_the_original_shared_claim_and_its_deadline() {
    let mut r = registry(4);
    let a = granted(
        r.acquire(origin(1), scope(b"a"), Mode::Shared, 0, 10, true)
            .unwrap(),
    );
    let b = granted(
        r.acquire(origin(2), scope(b"a"), Mode::Shared, 0, 20, true)
            .unwrap(),
    );
    assert_eq!(
        r.acquire(origin(1), scope(b"a"), Mode::Reserved, 5, 100, true)
            .unwrap(),
        Acquisition::Conflict
    );
    assert!(!r.cancel_before_effects(a, origin(1), false).unwrap());
    assert_eq!(
        r.acquire(origin(3), scope(b"a"), Mode::Reserved, 5, 100, true)
            .unwrap(),
        Acquisition::Conflict
    );
    // The refused upgrade did not extend the first writer's lifetime.
    assert_eq!(
        r.renew(a, origin(1), 10, 100, true).unwrap_err().code,
        ErrorCode::Conflict
    );
    assert!(r.expire(a, origin(1), 10, true).unwrap());
    assert!(r.finish(b, origin(2), true).unwrap());
    granted(
        r.acquire(origin(3), scope(b"a"), Mode::Reserved, 10, 100, true)
            .unwrap(),
    );
}

#[test]
fn expired_writer_still_blocks_until_its_participant_is_fenced() {
    let mut r = registry(2);
    let a = granted(
        r.acquire(origin(1), scope(b"a"), Mode::Reserved, 0, 10, true)
            .unwrap(),
    );
    assert_eq!(
        r.acquire(origin(2), scope(b"a"), Mode::Shared, 10, 100, true)
            .unwrap(),
        Acquisition::Conflict
    );
    assert!(!r.expire(a, origin(1), 10, false).unwrap());
    assert_eq!(
        r.acquire(origin(2), scope(b"a"), Mode::Shared, 11, 100, true)
            .unwrap(),
        Acquisition::Conflict
    );
    assert!(r.expire(a, origin(1), 11, true).unwrap());
    let b = granted(
        r.acquire(origin(2), scope(b"a"), Mode::Reserved, 11, 100, true)
            .unwrap(),
    );
    assert!(b.serial > a.serial);
    assert!(!r.finish(a, origin(1), true).unwrap());
    assert_eq!(
        r.acquire(origin(3), scope(b"a"), Mode::Shared, 11, 100, true)
            .unwrap(),
        Acquisition::Conflict
    );
}

#[test]
fn preparation_and_uncertainty_pin_reservations_until_confirmed_completion() {
    for uncertain_before_prepare in [false, true] {
        let mut r = registry(2);
        let a = granted(
            r.acquire(origin(1), scope(b"a"), Mode::Reserved, 0, 10, true)
                .unwrap(),
        );
        if uncertain_before_prepare {
            r.uncertain(a, origin(1)).unwrap();
        } else {
            r.prepare(a, origin(1), 1, true).unwrap();
            r.prepare(a, origin(1), 100, true).unwrap();
            assert!(!r.expire(a, origin(1), 100, true).unwrap());
            r.uncertain(a, origin(1)).unwrap();
        }
        assert!(!r.expire(a, origin(1), 100, true).unwrap());
        assert!(!r.cancel_before_effects(a, origin(1), true).unwrap());
        assert!(!r.finish(a, origin(1), false).unwrap());
        assert_eq!(
            r.renew(a, origin(1), 100, 100, true).unwrap_err().code,
            ErrorCode::Conflict
        );
        assert_eq!(
            r.prepare(a, origin(1), 100, true).unwrap_err().code,
            ErrorCode::Conflict
        );
        assert_eq!(
            r.acquire(origin(2), scope(b"a"), Mode::Shared, 100, 100, true)
                .unwrap(),
            Acquisition::Conflict
        );
        assert!(r.finish(a, origin(1), true).unwrap());
        granted(
            r.acquire(origin(2), scope(b"a"), Mode::Reserved, 100, 100, true)
                .unwrap(),
        );
    }
}

#[test]
fn foreign_origins_ids_and_lost_authority_cannot_modify_a_claim() {
    let mut r = registry(2);
    let a = granted(
        r.acquire(origin(1), scope(b"a"), Mode::Reserved, 0, 100, true)
            .unwrap(),
    );
    let mut lease_changed = origin(1);
    lease_changed.participant_lease += 1;
    assert_eq!(
        r.acquire(
            lease_changed,
            scope(b"elsewhere"),
            Mode::Shared,
            1,
            100,
            true
        )
        .unwrap_err()
        .code,
        ErrorCode::Conflict
    );
    for foreign in [origin(2), lease_changed] {
        assert_eq!(
            r.finish(a, foreign, true).unwrap_err().code,
            ErrorCode::Conflict
        );
        assert_eq!(
            r.uncertain(a, foreign).unwrap_err().code,
            ErrorCode::Conflict
        );
        assert_eq!(
            r.cancel_before_effects(a, foreign, true).unwrap_err().code,
            ErrorCode::Conflict
        );
    }
    for wrong in [
        Id { owner: 1, ..a },
        Id {
            incarnation: 8,
            ..a
        },
        Id { serial: 0, ..a },
    ] {
        assert_eq!(
            r.finish(wrong, origin(1), true).unwrap_err().code,
            ErrorCode::Conflict
        );
    }
    assert_eq!(
        r.renew(a, origin(1), 2, 100, false).unwrap_err().code,
        ErrorCode::Conflict
    );
    assert_eq!(
        r.prepare(a, origin(1), 2, false).unwrap_err().code,
        ErrorCode::Conflict
    );
    assert_eq!(
        r.acquire(origin(1), scope(b"a"), Mode::Shared, 2, 100, false)
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    );
    assert_eq!(
        r.acquire(origin(2), scope(b"a"), Mode::Shared, 2, 100, true)
            .unwrap(),
        Acquisition::Conflict
    );
}

#[test]
fn recovery_restores_claims_before_admission_and_old_handles_cannot_release_them() {
    let mut old = registry(2);
    let id = granted(
        old.acquire(origin(1), scope(b"a"), Mode::Reserved, 0, 10, true)
            .unwrap(),
    );
    old.prepare(id, origin(1), 1, true).unwrap();
    let mut recovered = Registry::new(0, 8, 2).unwrap();
    assert_eq!(
        recovered
            .acquire(origin(2), scope(b"a"), Mode::Shared, 0, 10, true)
            .unwrap_err()
            .code,
        ErrorCode::Busy
    );
    let saved = recovered
        .restore(origin(1), scope(b"a"), Mode::Reserved)
        .unwrap();
    assert_eq!(
        recovered
            .restore(origin(1), scope(b"a"), Mode::Reserved)
            .unwrap(),
        saved
    );
    assert_eq!(recovered.len(), 1);
    recovered.finish_recovery().unwrap();
    assert_eq!(
        recovered.finish(id, origin(1), true).unwrap_err().code,
        ErrorCode::Conflict
    );
    assert!(!recovered
        .expire(saved, origin(1), u64::MAX - 10, true)
        .unwrap());
    assert_eq!(
        recovered
            .acquire(origin(2), scope(b"a"), Mode::Shared, u64::MAX - 10, 1, true)
            .unwrap(),
        Acquisition::Conflict
    );
    assert!(recovered.finish(saved, origin(1), true).unwrap());
    granted(
        recovered
            .acquire(origin(2), scope(b"a"), Mode::Shared, u64::MAX - 10, 1, true)
            .unwrap(),
    );
}

#[test]
fn malformed_or_incomplete_recovery_cannot_be_marked_ready() {
    for failure in 0..4 {
        let mut r = Registry::new(0, 7, 1).unwrap();
        r.restore(origin(1), scope(b"a"), Mode::Reserved).unwrap();
        let error = match failure {
            0 => r.restore(origin(2), scope(b"a"), Mode::Shared),
            1 => r.restore(origin(1), scope(b"a"), Mode::Shared),
            2 => r.restore(origin(2), scope(b"b"), Mode::Shared),
            _ => {
                let mut bad = origin(2);
                bad.participant_lease = 0;
                r.restore(bad, scope(b"b"), Mode::Shared)
            }
        };
        assert!(error.is_err());
        assert!(!r.is_ready());
        assert_eq!(r.finish_recovery().unwrap_err().code, ErrorCode::Fatal);
        assert_eq!(
            r.acquire(origin(3), scope(b"c"), Mode::Shared, 1, 10, true)
                .unwrap_err()
                .code,
            ErrorCode::Busy
        );
    }
}

#[test]
fn partial_multi_owner_acquisition_is_cancelled_without_exposing_a_writer() {
    let mut remote = Registry::new(1, 8, 4).unwrap();
    remote.finish_recovery().unwrap();
    let mut owners = [registry(4), remote];
    let old = granted(
        owners[1]
            .acquire(origin(1), scope(b"a"), Mode::Shared, 0, 100, true)
            .unwrap(),
    );
    let partial = granted(
        owners[0]
            .acquire(origin(2), scope(b"a"), Mode::Reserved, 0, 100, true)
            .unwrap(),
    );
    assert_eq!(
        owners[1]
            .acquire(origin(2), scope(b"a"), Mode::Reserved, 0, 100, true)
            .unwrap(),
        Acquisition::Conflict
    );
    assert!(owners[0]
        .cancel_before_effects(partial, origin(2), true)
        .unwrap());
    assert!(owners[0].is_empty());
    assert_eq!(owners[1].len(), 1);
    assert!(owners[1].finish(old, origin(1), true).unwrap());
    let mut prepared = Vec::new();
    for owner in &mut owners {
        let id = granted(
            owner
                .acquire(origin(2), scope(b"a"), Mode::Reserved, 1, 100, true)
                .unwrap(),
        );
        owner.prepare(id, origin(2), 2, true).unwrap();
        assert!(!owner.cancel_before_effects(id, origin(2), true).unwrap());
        prepared.push(id);
    }
    assert!(owners[0].finish(prepared[0], origin(2), true).unwrap());
    let partial = granted(
        owners[0]
            .acquire(origin(3), scope(b"a"), Mode::Shared, 3, 100, true)
            .unwrap(),
    );
    assert_eq!(
        owners[1]
            .acquire(origin(3), scope(b"a"), Mode::Shared, 3, 100, true)
            .unwrap(),
        Acquisition::Conflict
    );
    assert!(owners[0]
        .cancel_before_effects(partial, origin(3), true)
        .unwrap());
    assert!(owners[1].finish(prepared[1], origin(2), true).unwrap());
    for owner in &mut owners {
        granted(
            owner
                .acquire(origin(3), scope(b"a"), Mode::Reserved, 4, 100, true)
                .unwrap(),
        );
    }
}

#[test]
fn capacity_and_invalid_inputs_refuse_without_replacing_claims() {
    assert!(Registry::new(0, 0, 1).is_err());
    assert!(Registry::new(0, 7, 0).is_err());
    assert!(Registry::new(0, 7, MAX_WRITER_CLAIMS + 1).is_err());
    assert!(Scope::new(1, vec![0; sto_core::limits::MAX_KEY + 1]).is_err());
    let mut r = registry(1);
    let a = granted(
        r.acquire(origin(1), scope(b"a"), Mode::Shared, 1, 100, true)
            .unwrap(),
    );
    assert_eq!(
        r.acquire(origin(2), scope(b"b"), Mode::Shared, 1, 100, true)
            .unwrap(),
        Acquisition::Capacity
    );
    assert_eq!(
        granted(
            r.acquire(origin(1), scope(b"a"), Mode::Reserved, 1, 100, true)
                .unwrap()
        ),
        a
    );
    assert_eq!(
        r.acquire(origin(2), scope(b"a"), Mode::Shared, 1, 100, true)
            .unwrap(),
        Acquisition::Conflict
    );
    assert_eq!(
        r.acquire(origin(2), scope(b"b"), Mode::Shared, 1, 0, true)
            .unwrap_err()
            .code,
        ErrorCode::Invalid
    );
    assert_eq!(
        r.renew(a, origin(1), 0, 100, true).unwrap_err().code,
        ErrorCode::Invalid
    );
    assert_eq!(
        r.acquire(origin(2), scope(b"b"), Mode::Shared, u64::MAX, 1, true)
            .unwrap_err()
            .code,
        ErrorCode::Invalid
    );
    assert_eq!(r.len(), 1);
    assert!(r.finish(a, origin(1), true).unwrap());
}

#[test]
fn authority_recovery_preserves_frozen_and_active_claims_without_reusing_ids() {
    let mut r = registry(4);
    let active = granted(
        r.acquire(origin(1), scope(b"a"), Mode::Shared, 0, 100, true)
            .unwrap(),
    );
    let frozen = granted(
        r.acquire(origin(2), scope(b"b"), Mode::Reserved, 0, 100, true)
            .unwrap(),
    );
    r.prepare(frozen, origin(2), 1, true).unwrap();
    r.uncertain(frozen, origin(2)).unwrap();
    r.begin_recovery().unwrap();
    assert!(!r.is_ready());
    assert_eq!(r.len(), 2);
    assert!(r
        .acquire(origin(3), scope(b"c"), Mode::Reserved, 2, 100, true)
        .is_err());
    assert_eq!(
        r.restore(origin(2), scope(b"b"), Mode::Reserved).unwrap(),
        frozen
    );
    // Confirmed abort can still retire the old active actor during recovery.
    assert!(r.finish(active, origin(1), true).unwrap());
    r.finish_recovery().unwrap();
    assert_eq!(
        r.acquire(origin(3), scope(b"b"), Mode::Shared, 1000, 100, true)
            .unwrap(),
        Acquisition::Conflict
    );
    assert!(!r.expire(frozen, origin(2), 1000, true).unwrap());
    assert!(r.finish(frozen, origin(2), true).unwrap());
    let next = granted(
        r.acquire(origin(3), scope(b"b"), Mode::Reserved, 1000, 100, true)
            .unwrap(),
    );
    assert!(next.serial > frozen.serial);
}

#[test]
fn recovery_cannot_turn_an_active_claim_into_prepared_metadata_or_clear_failure() {
    let mut r = registry(2);
    granted(
        r.acquire(origin(1), scope(b"a"), Mode::Reserved, 0, 100, true)
            .unwrap(),
    );
    r.begin_recovery().unwrap();
    assert!(r.restore(origin(1), scope(b"a"), Mode::Reserved).is_err());
    assert!(!r.is_ready());
    assert_eq!(r.begin_recovery().unwrap_err().code, ErrorCode::Fatal);
    assert_eq!(r.finish_recovery().unwrap_err().code, ErrorCode::Fatal);
    assert_eq!(r.len(), 1);
}

#[test]
fn reader_exclusion_requires_the_exact_live_final_reserved_claim() {
    let mut r = registry(8);
    let scope = scope(b"db/");
    let a = granted(
        r.acquire(origin(1), scope.clone(), Mode::Shared, 0, 100, true)
            .unwrap(),
    );
    assert!(r.check_reserved(a, origin(1), &scope, 1, true).is_err());
    let b = granted(r.promote(a, origin(1), 2, 100, true).unwrap());
    assert!(r.check_reserved(b, origin(1), &scope, 3, true).is_err());
    r.confirm_promotion(b, origin(1), 4, true).unwrap();
    r.check_reserved(b, origin(1), &scope, 5, true).unwrap();
    assert!(r.check_reserved(a, origin(1), &scope, 6, true).is_err());
    assert!(r.check_reserved(b, origin(2), &scope, 7, true).is_err());
    assert!(r
        .check_reserved(
            b,
            origin(1),
            &Scope::new(1, b"db/child".to_vec()).unwrap(),
            8,
            true
        )
        .is_err());
    assert!(r.check_reserved(b, origin(1), &scope, 9, false).is_err());
    r.begin_recovery().unwrap();
    assert!(r.check_reserved(b, origin(1), &scope, 10, true).is_err());
    r.finish_recovery().unwrap();
    r.check_reserved(b, origin(1), &scope, 101, true).unwrap();
    assert!(r.check_reserved(b, origin(1), &scope, 102, true).is_err());
    r.finish(b, origin(1), true).unwrap();
    let fresh = granted(
        r.acquire(origin(2), scope.clone(), Mode::Reserved, 103, 100, true)
            .unwrap(),
    );
    r.check_reserved(fresh, origin(2), &scope, 104, true)
        .unwrap();
    r.prepare(fresh, origin(2), 105, true).unwrap();
    assert!(r
        .check_reserved(fresh, origin(2), &scope, 106, true)
        .is_err());
}
