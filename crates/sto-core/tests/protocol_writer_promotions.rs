#![cfg(feature = "protocol")]
use sto_core::protocol::{
    journal::TransactionId,
    read_lease::Origin,
    write_reservations::{Acquisition, Id, Mode, Registry, Scope},
};

fn origin(attempt: u64) -> Origin {
    Origin {
        transaction: TransactionId {
            coordinator: 0,
            worker: 1,
            incarnation: 2,
            attempt,
        },
        participant_lease: 3,
        term: 0,
    }
}
fn scope() -> Scope {
    Scope::new(1, b"db/".to_vec()).unwrap()
}
fn registry(owner: u32, capacity: usize) -> Registry {
    let mut registry = Registry::new(owner, 7, capacity).unwrap();
    registry.finish_recovery().unwrap();
    registry
}
fn granted(result: Acquisition) -> Id {
    match result {
        Acquisition::Granted(id) => id,
        other => panic!("expected granted ownership, got {other:?}"),
    }
}
fn acquire(r: &mut Registry, attempt: u64, mode: Mode, now: u64) -> Id {
    granted(
        r.acquire(origin(attempt), scope(), mode, now, 100, true)
            .unwrap(),
    )
}

#[test]
fn refused_second_owner_restores_shared_ownership_without_releasing_the_original_writer() {
    let mut a = registry(0, 4);
    let mut b = registry(1, 4);
    let old_a = acquire(&mut a, 1, Mode::Shared, 0);
    let old_b = acquire(&mut b, 1, Mode::Shared, 0);
    let competing_b = acquire(&mut b, 2, Mode::Shared, 0);
    let token = granted(a.promote(old_a, origin(1), 1, 100, true).unwrap());
    assert_ne!(token, old_a);
    assert_eq!(
        b.promote(old_b, origin(1), 1, 100, true).unwrap(),
        Acquisition::Conflict
    );
    a.revert_promotion(token, origin(1), 2, true).unwrap();
    a.revert_promotion(token, origin(1), 2, true).unwrap();
    let later_a = acquire(&mut a, 3, Mode::Shared, 2);
    assert_eq!(
        a.acquire(origin(4), scope(), Mode::Reserved, 2, 100, true)
            .unwrap(),
        Acquisition::Conflict
    );
    assert!(a.finish(later_a, origin(3), true).unwrap());
    assert!(b.finish(competing_b, origin(2), true).unwrap());
    let next_a = granted(a.promote(token, origin(1), 3, 100, true).unwrap());
    let next_b = granted(b.promote(old_b, origin(1), 3, 100, true).unwrap());
    assert_ne!(next_a, token);
    assert!(a.revert_promotion(token, origin(1), 3, true).is_err());
    assert!(a.confirm_promotion(token, origin(1), 3, true).is_err());
    a.confirm_promotion(next_a, origin(1), 4, true).unwrap();
    b.confirm_promotion(next_b, origin(1), 4, true).unwrap();
    assert!(a.revert_promotion(token, origin(1), 4, true).is_err());
    for r in [&mut a, &mut b] {
        assert_eq!(
            r.acquire(origin(5), scope(), Mode::Shared, 4, 100, true)
                .unwrap(),
            Acquisition::Conflict
        );
    }
    assert!(a.finish(next_a, origin(1), true).unwrap());
    assert!(b.finish(next_b, origin(1), true).unwrap());
}

#[test]
fn promotion_replaces_one_slot_at_capacity_and_confirmation_permanently_rejects_revert() {
    let mut r = registry(0, 1);
    let old = acquire(&mut r, 1, Mode::Shared, 0);
    let token = granted(r.promote(old, origin(1), 1, 100, true).unwrap());
    assert_eq!(r.len(), 1);
    assert!(token.serial > old.serial);
    assert!(!r.finish(old, origin(1), true).unwrap());
    assert!(r.renew(old, origin(1), 1, 100, true).is_err());
    assert_eq!(
        granted(r.promote(token, origin(1), 2, 100, true).unwrap()),
        token
    );
    assert!(!r.cancel_before_effects(token, origin(1), true).unwrap());
    assert!(r.prepare(token, origin(1), 2, true).is_err());
    r.confirm_promotion(token, origin(1), 3, true).unwrap();
    r.confirm_promotion(token, origin(1), 3, true).unwrap();
    assert!(r.revert_promotion(token, origin(1), 3, true).is_err());
    assert!(!r.cancel_before_effects(token, origin(1), true).unwrap());
    assert_eq!(acquire(&mut r, 1, Mode::Shared, 3), token);
    assert_eq!(
        r.acquire(origin(2), scope(), Mode::Shared, 3, 100, true)
            .unwrap(),
        Acquisition::Conflict
    );
    r.prepare(token, origin(1), 4, true).unwrap();
    assert!(r.revert_promotion(token, origin(1), 4, true).is_err());
    assert!(r.confirm_promotion(token, origin(1), 4, true).is_err());
    assert!(r.promote(token, origin(1), 4, 100, true).is_err());
    assert!(r.finish(token, origin(1), true).unwrap());
}

#[test]
fn tentative_promotions_cannot_bypass_confirmation_through_acquire_prepare_or_recovery() {
    let mut r = registry(0, 4);
    let old = acquire(&mut r, 1, Mode::Shared, 0);
    let token = granted(r.promote(old, origin(1), 1, 100, true).unwrap());
    for mode in [Mode::Shared, Mode::Reserved] {
        assert!(r.acquire(origin(1), scope(), mode, 1, 100, true).is_err());
    }
    assert!(r.prepare(token, origin(1), 1, true).is_err());
    assert!(!r.cancel_before_effects(token, origin(1), true).unwrap());
    // An unknown response freezes protection even before confirmation. It
    // cannot be reinterpreted as a final durable Reserved record on recovery.
    r.uncertain(token, origin(1)).unwrap();
    assert!(r.confirm_promotion(token, origin(1), 2, true).is_err());
    assert!(r.revert_promotion(token, origin(1), 2, true).is_err());
    assert!(!r.expire(token, origin(1), 1000, true).unwrap());
    r.begin_recovery().unwrap();
    assert!(r.restore(origin(1), scope(), Mode::Reserved).is_err());
    assert!(r.finish_recovery().is_err());
    assert!(r.finish(token, origin(1), true).unwrap());
}

#[test]
fn promotion_tokens_are_bound_to_exact_owner_incarnation_origin_and_live_authority() {
    for healthy in [false, true] {
        for now in [2, 6] {
            let mut r = registry(0, 2);
            let old = granted(
                r.acquire(origin(1), scope(), Mode::Shared, 0, 5, true)
                    .unwrap(),
            );
            let token = granted(r.promote(old, origin(1), 1, 5, true).unwrap());
            for wrong in [
                Id { owner: 1, ..token },
                Id {
                    incarnation: 8,
                    ..token
                },
                old,
            ] {
                assert!(r.confirm_promotion(wrong, origin(1), now, healthy).is_err());
                assert!(r.revert_promotion(wrong, origin(1), now, healthy).is_err());
            }
            assert!(r.confirm_promotion(token, origin(2), now, healthy).is_err());
            assert!(r.revert_promotion(token, origin(2), now, healthy).is_err());
            if healthy && now < 6 {
                r.revert_promotion(token, origin(1), now, healthy).unwrap();
                let other = acquire(&mut r, 2, Mode::Shared, now);
                assert!(r.finish(other, origin(2), true).unwrap());
            } else {
                assert!(r.confirm_promotion(token, origin(1), now, healthy).is_err());
                assert!(r.revert_promotion(token, origin(1), now, healthy).is_err());
                assert_eq!(
                    r.acquire(origin(2), scope(), Mode::Shared, now, 100, true)
                        .unwrap(),
                    Acquisition::Conflict
                );
            }
            assert!(!r.expire(token, origin(1), 6, false).unwrap());
            assert!(r.expire(token, origin(1), 6, true).unwrap());
            acquire(&mut r, 2, Mode::Reserved, 6);
        }
    }
}

#[test]
fn recovery_closes_promotion_and_only_final_frozen_modes_restore() {
    for confirm in [false, true] {
        let mut r = registry(0, 2);
        let old = acquire(&mut r, 1, Mode::Shared, 0);
        let token = granted(r.promote(old, origin(1), 1, 100, true).unwrap());
        r.begin_recovery().unwrap();
        assert!(r.promote(token, origin(1), 2, 100, true).is_err());
        assert!(r.confirm_promotion(token, origin(1), 2, true).is_err());
        assert!(r.revert_promotion(token, origin(1), 2, true).is_err());
        r.finish_recovery().unwrap();
        let mode = if confirm {
            r.confirm_promotion(token, origin(1), 3, true).unwrap();
            Mode::Reserved
        } else {
            r.revert_promotion(token, origin(1), 3, true).unwrap();
            assert!(r.confirm_promotion(token, origin(1), 3, true).is_err());
            assert!(!r.cancel_before_effects(token, origin(1), true).unwrap());
            Mode::Shared
        };
        r.prepare(token, origin(1), 4, true).unwrap();
        r.begin_recovery().unwrap();
        assert_eq!(r.restore(origin(1), scope(), mode).unwrap(), token);
        r.finish_recovery().unwrap();
        let mut reopened = Registry::new(0, 8, 2).unwrap();
        let restored = reopened.restore(origin(1), scope(), mode).unwrap();
        reopened.finish_recovery().unwrap();
        assert!(reopened
            .revert_promotion(restored, origin(1), 5, true)
            .is_err());
        assert!(reopened.promote(restored, origin(1), 5, 100, true).is_err());
        assert_eq!(
            reopened
                .acquire(origin(2), scope(), Mode::Reserved, 5, 100, true)
                .unwrap(),
            Acquisition::Conflict
        );
        assert!(reopened.finish(restored, origin(1), true).unwrap());
    }
}

#[test]
fn local_acquire_after_revert_invalidates_the_old_downgrade_token() {
    let mut r = registry(0, 4);
    let old = acquire(&mut r, 1, Mode::Shared, 0);
    let token = granted(r.promote(old, origin(1), 1, 100, true).unwrap());
    r.revert_promotion(token, origin(1), 2, true).unwrap();
    assert_eq!(acquire(&mut r, 1, Mode::Reserved, 3), token);
    assert!(r.revert_promotion(token, origin(1), 3, true).is_err());
    assert_eq!(
        r.acquire(origin(2), scope(), Mode::Shared, 3, 100, true)
            .unwrap(),
        Acquisition::Conflict
    );
    assert!(r.finish(token, origin(1), true).unwrap());
}

#[test]
fn refused_promotion_preserves_the_old_claim_id_and_does_not_extend_its_deadline() {
    let mut r = registry(0, 4);
    let old = granted(
        r.acquire(origin(1), scope(), Mode::Shared, 0, 10, true)
            .unwrap(),
    );
    let other = acquire(&mut r, 2, Mode::Shared, 0);
    assert_eq!(
        r.promote(old, origin(1), 5, 100, true).unwrap(),
        Acquisition::Conflict
    );
    assert!(r.renew(old, origin(1), 10, 100, true).is_err());
    assert!(!r.expire(old, origin(1), 10, false).unwrap());
    assert!(r.expire(old, origin(1), 10, true).unwrap());
    assert!(r.finish(other, origin(2), true).unwrap());
    acquire(&mut r, 3, Mode::Reserved, 10);
}

#[test]
fn promotion_keeps_the_exact_table_prefix_while_disjoint_scopes_remain_available() {
    let mut r = registry(0, 4);
    let old = acquire(&mut r, 1, Mode::Shared, 0);
    let token = granted(r.promote(old, origin(1), 1, 100, true).unwrap());
    for blocked in [
        Scope::new(1, vec![]).unwrap(),
        Scope::new(1, b"db/child".to_vec()).unwrap(),
    ] {
        assert_eq!(
            r.acquire(origin(2), blocked, Mode::Shared, 1, 100, true)
                .unwrap(),
            Acquisition::Conflict
        );
    }
    for independent in [
        Scope::new(1, b"other/".to_vec()).unwrap(),
        Scope::new(2, b"db/".to_vec()).unwrap(),
    ] {
        let other = granted(
            r.acquire(origin(2), independent, Mode::Reserved, 1, 100, true)
                .unwrap(),
        );
        assert!(r.finish(other, origin(2), true).unwrap());
    }
    r.revert_promotion(token, origin(1), 2, true).unwrap();
    acquire(&mut r, 2, Mode::Shared, 2);
}
