#![cfg(feature = "protocol")]
use sto_core::protocol::verified::write_reservation::{self as core, Lease, Mode, Phase};

#[test]
fn promotion_decisions_require_live_exact_ownership_and_cannot_undo_confirmation() {
    use core::Promotion;
    for phase in [Phase::Active, Phase::Prepared, Phase::Uncertain] {
        for mode in [Mode::Shared, Mode::Reserved] {
            for promotion in [
                Promotion::None,
                Promotion::Pending,
                Promotion::Confirmed,
                Promotion::Reverted,
            ] {
                let lease = Lease {
                    incarnation: 7,
                    serial: 11,
                    deadline: 100,
                    phase,
                };
                assert_eq!(
                    core::promotion_is_final(promotion),
                    promotion != Promotion::Pending
                );
                for (incarnation, serial) in [(7, 11), (8, 11), (7, 12), (0, 11), (7, 0)] {
                    for now in [99, 100, u64::MAX] {
                        for healthy in [false, true] {
                            let live = incarnation == 7
                                && serial == 11
                                && phase == Phase::Active
                                && now < 100
                                && healthy;
                            let shared = mode == Mode::Shared;
                            let pending = promotion == Promotion::Pending;
                            let reverted = promotion == Promotion::Reverted;
                            assert_eq!(
                                core::may_promote(
                                    lease,
                                    incarnation,
                                    serial,
                                    mode,
                                    promotion,
                                    now,
                                    healthy
                                ),
                                live && ((shared && (promotion == Promotion::None || reverted))
                                    || (!shared && pending))
                            );
                            assert_eq!(
                                core::may_confirm_promotion(
                                    lease,
                                    incarnation,
                                    serial,
                                    mode,
                                    promotion,
                                    now,
                                    healthy
                                ),
                                live && !shared && (pending || promotion == Promotion::Confirmed)
                            );
                            assert_eq!(
                                core::may_revert_promotion(
                                    lease,
                                    incarnation,
                                    serial,
                                    mode,
                                    promotion,
                                    now,
                                    healthy
                                ),
                                live && ((!shared && pending) || (shared && reverted))
                            );
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn binary_prefix_scopes_overlap_exactly_within_the_same_table() {
    let mut keys = vec![vec![]];
    for a in [0, 1, 127, 255] {
        keys.push(vec![a]);
        for b in [0, 1, 127, 255] {
            keys.push(vec![a, b]);
        }
    }
    keys.push(vec![255; 1024]);
    keys.push(vec![255; 1023]);
    for left in &keys {
        for right in &keys {
            assert_eq!(core::is_prefix(left, right), right.starts_with(left));
            for table in [1, 2] {
                assert_eq!(
                    core::overlaps(1, left, table, right),
                    table == 1 && (left.starts_with(right) || right.starts_with(left))
                );
            }
        }
    }
}

#[test]
fn only_shared_foreign_writers_can_overlap_and_repetition_never_downgrades() {
    for left in [Mode::Shared, Mode::Reserved] {
        for right in [Mode::Shared, Mode::Reserved] {
            for same in [false, true] {
                for overlap in [false, true] {
                    assert_eq!(
                        core::compatible(left, right, same, overlap),
                        same || !overlap || (left == Mode::Shared && right == Mode::Shared)
                    );
                }
            }
            assert_eq!(
                core::stronger(left, right),
                if left == Mode::Reserved || right == Mode::Reserved {
                    Mode::Reserved
                } else {
                    Mode::Shared
                }
            );
        }
    }
}

#[test]
fn prepared_and_uncertain_claims_require_confirmed_physical_completion() {
    for phase in [Phase::Active, Phase::Prepared, Phase::Uncertain] {
        let lease = Lease {
            incarnation: 7,
            serial: 11,
            deadline: 100,
            phase,
        };
        for now in [0, 99, 100, u64::MAX] {
            for confirmed in [false, true] {
                for (incarnation, serial) in [(7, 11), (0, 11), (7, 0), (8, 11), (7, 12)] {
                    let same = incarnation == 7 && serial == 11;
                    assert_eq!(
                        core::may_expire(lease, incarnation, serial, now, confirmed),
                        same && phase == Phase::Active && now >= 100 && confirmed
                    );
                    assert_eq!(
                        core::may_finish(lease, incarnation, serial, confirmed),
                        same && confirmed
                    );
                    assert_eq!(
                        core::may_cancel(lease, incarnation, serial, confirmed),
                        same && phase == Phase::Active && confirmed
                    );
                    assert_eq!(
                        core::may_change(lease, incarnation, serial, now, confirmed),
                        same && phase == Phase::Active && now < 100 && confirmed
                    );
                    assert_eq!(
                        core::prepare(lease, incarnation, serial, now, confirmed).is_some(),
                        same && phase == Phase::Active && now < 100 && confirmed
                    );
                    assert_eq!(core::uncertain(lease, incarnation, serial).is_some(), same);
                    for deadline in [99, 100, 101, u64::MAX] {
                        assert_eq!(
                            core::renew(lease, incarnation, serial, now, deadline, confirmed)
                                .is_some(),
                            same && phase == Phase::Active
                                && now < 100
                                && confirmed
                                && deadline >= 100
                                && deadline > now
                        );
                    }
                }
            }
        }
    }
}
