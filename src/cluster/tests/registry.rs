//! Logical membership decisions run without storage, RPC or a transaction engine.
use mako_sharding::registry::*;

#[test]
fn grow_drain_and_retire_preserve_identity_and_completion_obligations() {
    let mut next = 1;
    for id in [1, 2, 9, 255] {
        next = allocate(next, id).unwrap();
        assert_eq!(
            allocate(next, id),
            None,
            "retired IDs cannot be allocated again"
        );
    }
    assert_eq!(allocate(next, 256), None);
    assert_eq!(allocate(next, u32::MAX), None);
    assert!(cancel(JOINING, false, false));
    assert!(!cancel(ACTIVE, false, false));
    assert!(!cancel(JOINING, true, false));
    assert!(!activate(JOINING, false));
    assert!(activate(JOINING, true));
    assert!(can_coordinate(ACTIVE));
    assert!(drain(ACTIVE));
    assert!(!can_coordinate(DRAINING));
    assert!(can_participate(DRAINING));
    assert!(can_migrate(DRAINING, ACTIVE));
    assert!(!seal(DRAINING, true, false));
    assert!(!seal(DRAINING, false, true));
    assert!(seal(DRAINING, false, false));
    assert!(!can_participate(REMOVING));
    // A saved outcome alone is not a retirement certificate. Existing pins,
    // prepared participants and coordinator acknowledgements must all finish.
    for missing in 0..4 {
        let mut evidence = [true; 4];
        evidence[missing] = false;
        assert!(!retire(
            REMOVING,
            evidence[0],
            evidence[1],
            evidence[2],
            evidence[3]
        ));
    }
    assert!(retire(REMOVING, true, true, true, true));
    assert!(!can_coordinate(REMOVED));
    assert!(!can_participate(REMOVED));
    assert!(!activate(REMOVED, true));
}

#[test]
fn every_lifecycle_and_version_boundary_is_checked() {
    for phase in 0..=u8::MAX {
        assert_eq!(can_coordinate(phase), phase == ACTIVE);
        assert_eq!(can_participate(phase), phase == ACTIVE || phase == DRAINING);
        assert_eq!(drain(phase), phase == ACTIVE);
        for destination in [JOINING, ACTIVE, DRAINING, REMOVING, REMOVED, 255] {
            assert_eq!(
                can_migrate(phase, destination),
                (phase == ACTIVE || phase == DRAINING) && destination == ACTIVE
            );
        }
        for bits in 0..16 {
            let flags = [bits & 1 != 0, bits & 2 != 0, bits & 4 != 0, bits & 8 != 0];
            assert_eq!(
                retire(phase, flags[0], flags[1], flags[2], flags[3]),
                phase == REMOVING && bits == 15
            );
        }
    }
    for old in [0, 1, 42, u64::MAX] {
        assert!(accept_version(old, old, true));
        assert!(!accept_version(old, old, false));
        if old > 0 {
            assert!(!accept_version(old, old - 1, true));
        }
        if old < u64::MAX {
            assert!(accept_version(old, old + 1, false));
        }
    }
}

#[test]
fn replica_changes_require_current_authority_and_matching_completion() {
    for phase in 0..=REMOVED {
        for pending in [false,true] {
            for expected in 0..4 {
                for actual in 0..4 {
                    assert_eq!(can_reconfigure(phase,pending,expected,actual),
                        (phase == ACTIVE || phase == DRAINING) && !pending && expected == actual);
                    for desired in [false,true] {
                        assert_eq!(replica_complete(expected,actual,desired),actual > expected && desired);
                    }
                }
            }
        }
    }
}
