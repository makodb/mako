#![cfg(feature = "protocol")]
use sto_core::protocol::{
    journal::TransactionId,
    read_lease::Origin,
    reader_exclusion::{Exclusion, GateId, Phase, ReadAdmission, ReaderId, Registry},
    wire::ErrorCode,
    write_reservations::Scope,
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
fn registry(owner: u32, capacity: usize) -> Registry {
    let mut registry = Registry::new(owner, 7, capacity, capacity).unwrap();
    registry.finish_recovery().unwrap();
    registry
}
fn read(r: &mut Registry, attempt: u64, prefix: &[u8]) -> ReaderId {
    match r
        .acquire_reader(origin(attempt), scope(prefix), true)
        .unwrap()
    {
        ReadAdmission::Granted(id) => id,
        other => panic!("reader was not admitted: {other:?}"),
    }
}
fn gate(result: Exclusion) -> GateId {
    match result {
        Exclusion::Pending(id) | Exclusion::Granted(id) => id,
        other => panic!("gate missing: {other:?}"),
    }
}

#[path = "protocol_support/reader_scope_sets.rs"]
mod scopes;
#[path = "protocol_support/reader_aliases.rs"]
mod aliases;

#[test]
fn pending_exclusion_blocks_new_reads_while_old_readers_finish() {
    let mut r = registry(0, 8);
    let old = read(&mut r, 1, b"db/a");
    let g = gate(
        r.request(origin(2), scope(b"db/a"), None, true, true)
            .unwrap(),
    );
    assert!(!r.state(g, origin(2)).unwrap().granted);
    assert_eq!(
        r.check_reader(old, origin(1), true).unwrap(),
        &scope(b"db/a")
    );
    assert_eq!(
        r.acquire_reader(origin(1), scope(b"db/a"), true).unwrap(),
        ReadAdmission::Granted(old)
    );
    assert_eq!(
        r.acquire_reader(origin(3), scope(b"db/a"), true).unwrap(),
        ReadAdmission::Blocked
    );
    assert!(!r.release_reader(old, origin(1), false).unwrap());
    assert_eq!(
        r.advance(g, origin(2), true, true).unwrap(),
        Exclusion::Pending(g)
    );
    assert!(r.release_reader(old, origin(1), true).unwrap());
    assert_eq!(
        r.advance(g, origin(2), true, true).unwrap(),
        Exclusion::Granted(g)
    );
    assert_eq!(
        r.acquire_reader(origin(3), scope(b"db/a"), true).unwrap(),
        ReadAdmission::Blocked
    );
    assert!(r.finish(g, origin(2), true).unwrap());
    read(&mut r, 3, b"db/a");
}

#[test]
fn aborting_a_fresh_failed_candidate_releases_only_its_gate() {
    let mut r = registry(0, 8);
    let old = read(&mut r, 1, b"db");
    let g = gate(
        r.request(origin(2), scope(b"db"), None, true, true)
            .unwrap(),
    );
    assert!(!r.finish(g, origin(2), false).unwrap());
    assert_eq!(
        r.acquire_reader(origin(3), scope(b"db"), true).unwrap(),
        ReadAdmission::Blocked
    );
    assert!(r.finish(g, origin(2), true).unwrap());
    r.check_reader(old, origin(1), true).unwrap();
    let next = read(&mut r, 3, b"db");
    assert_ne!(old, next);
    assert_eq!(r.reader_count(), 2);
}

#[test]
fn own_and_confirmed_successor_readers_do_not_block_exclusion() {
    let mut r = registry(0, 8);
    let source = read(&mut r, 1, b"db");
    assert!(r
        .completed_source(source, origin(1), &scope(b"db"), false, true)
        .is_err());
    assert!(r
        .completed_source(source, origin(1), &scope(b"other"), true, true)
        .is_err());
    assert!(r
        .completed_source(source, origin(2), &scope(b"db"), true, true)
        .is_err());
    let source = r
        .completed_source(source, origin(1), &scope(b"db"), true, true)
        .unwrap();
    let own = read(&mut r, 2, b"db");
    let result = r
        .request(origin(2), scope(b"db"), Some(source.clone()), true, true)
        .unwrap();
    let g = gate(result);
    assert_eq!(result, Exclusion::Granted(g));
    r.check_reader(own, origin(2), true).unwrap();
    assert!(r
        .request(origin(2), scope(b"db"), None, true, true)
        .is_err());
    assert_eq!(
        r.request(origin(2), scope(b"db"), Some(source), true, true)
            .unwrap(),
        Exclusion::Granted(g)
    );
    assert_eq!(
        r.acquire_reader(origin(3), scope(b"db"), true).unwrap(),
        ReadAdmission::Blocked
    );
}

#[test]
fn a_closed_source_capability_never_exempts_a_replacement_reader() {
    let mut r = registry(0, 8);
    let old = read(&mut r, 1, b"db");
    let source = r
        .completed_source(old, origin(1), &scope(b"db"), true, true)
        .unwrap();
    assert!(r.release_reader(old, origin(1), true).unwrap());
    let replacement = read(&mut r, 1, b"db");
    assert_ne!(old, replacement);
    assert!(r
        .request(origin(2), scope(b"db"), Some(source), true, true)
        .is_err());
    assert_eq!(r.gate_count(), 0);
    assert!(!r.release_reader(old, origin(1), true).unwrap());
    r.check_reader(replacement, origin(1), true).unwrap();
}

#[test]
fn pending_and_uncertain_ownership_cannot_prepare_or_disappear() {
    let mut r = registry(0, 8);
    let old = read(&mut r, 1, b"db");
    let g = gate(
        r.request(origin(2), scope(b"db"), None, true, true)
            .unwrap(),
    );
    assert!(r.prepare(g, origin(2), true, true).is_err());
    r.uncertain(g, origin(2)).unwrap();
    assert_eq!(r.state(g, origin(2)).unwrap().phase, Phase::Uncertain);
    assert!(!r.state(g, origin(2)).unwrap().granted);
    r.release_reader(old, origin(1), true).unwrap();
    assert!(r.advance(g, origin(2), true, true).is_err());
    assert!(r.prepare(g, origin(2), true, true).is_err());
    assert!(!r.finish(g, origin(2), false).unwrap());
    assert_eq!(
        r.acquire_reader(origin(3), scope(b"db"), true).unwrap(),
        ReadAdmission::Blocked
    );
    r.finish(g, origin(2), true).unwrap();
    read(&mut r, 3, b"db");
}

#[test]
fn prepared_exclusion_requires_exact_physical_completion() {
    let mut r = registry(0, 8);
    let g = gate(
        r.request(origin(1), scope(b"db"), None, true, true)
            .unwrap(),
    );
    assert!(r.prepare(g, origin(1), false, true).is_err());
    assert!(r.prepare(g, origin(1), true, false).is_err());
    r.prepare(g, origin(1), true, true).unwrap();
    assert_eq!(r.state(g, origin(1)).unwrap().phase, Phase::Prepared);
    assert!(r
        .request(origin(1), scope(b"db"), None, true, true)
        .is_err());
    assert!(r.finish(g, origin(2), true).is_err());
    assert!(!r.finish(g, origin(1), false).unwrap());
    r.uncertain(g, origin(1)).unwrap();
    assert!(r.state(g, origin(1)).unwrap().granted);
    assert_eq!(
        r.acquire_reader(origin(2), scope(b"db"), true).unwrap(),
        ReadAdmission::Blocked
    );
    r.finish(g, origin(1), true).unwrap();
    let newer = gate(
        r.request(origin(2), scope(b"db"), None, true, true)
            .unwrap(),
    );
    assert_ne!(g, newer);
    assert!(!r.finish(g, origin(1), true).unwrap());
    assert_eq!(
        r.acquire_reader(origin(1), scope(b"db"), true).unwrap(),
        ReadAdmission::Blocked
    );
}

#[test]
fn prefix_overlap_and_physical_table_define_exclusion() {
    let mut r = registry(0, 16);
    let g = gate(
        r.request(origin(1), scope(b"db/a"), None, true, true)
            .unwrap(),
    );
    for prefix in [b"".as_slice(), b"db/", b"db/a", b"db/a/child"] {
        assert_eq!(
            r.acquire_reader(origin(2), scope(prefix), true).unwrap(),
            ReadAdmission::Blocked
        );
        assert_eq!(
            r.request(origin(2), scope(prefix), None, true, true)
                .unwrap(),
            Exclusion::Blocked
        );
    }
    read(&mut r, 2, b"db/b");
    assert!(matches!(
        r.acquire_reader(origin(2), Scope::new(2, vec![]).unwrap(), true)
            .unwrap(),
        ReadAdmission::Granted(_)
    ));
    let separate = gate(
        r.request(origin(3), scope(b"db/c"), None, true, true)
            .unwrap(),
    );
    r.finish(g, origin(1), true).unwrap();
    read(&mut r, 2, b"db/a");
    assert_eq!(
        r.acquire_reader(origin(4), scope(b"db/c"), true).unwrap(),
        ReadAdmission::Blocked
    );
    r.finish(separate, origin(3), true).unwrap();
}

#[test]
fn capacity_and_duplicates_preserve_existing_holders() {
    let mut r = registry(0, 1);
    let old = read(&mut r, 1, b"a");
    assert_eq!(
        r.acquire_reader(origin(2), scope(b"b"), true).unwrap(),
        ReadAdmission::Capacity
    );
    assert_eq!(
        r.acquire_reader(origin(1), scope(b"a"), true).unwrap(),
        ReadAdmission::Granted(old)
    );
    let g = gate(r.request(origin(2), scope(b"a"), None, true, true).unwrap());
    assert_eq!(
        r.request(origin(2), scope(b"a"), None, true, true).unwrap(),
        Exclusion::Pending(g)
    );
    assert_eq!(
        r.request(origin(3), scope(b"b"), None, true, true).unwrap(),
        Exclusion::Capacity
    );
    assert_eq!(r.reader_count(), 1);
    assert_eq!(r.gate_count(), 1);
    r.release_reader(old, origin(1), true).unwrap();
    assert_eq!(
        r.advance(g, origin(2), true, true).unwrap(),
        Exclusion::Granted(g)
    );
}

#[test]
fn lost_authority_and_changed_participant_identity_do_not_mutate_claims() {
    let mut r = registry(0, 8);
    let old = read(&mut r, 1, b"db");
    let mut fork = origin(1);
    fork.participant_lease += 1;
    assert!(r.acquire_reader(fork, scope(b"db"), true).is_err());
    assert!(r.request(fork, scope(b"db"), None, true, true).is_err());
    assert!(r.check_reader(old, origin(1), false).is_err());
    assert!(r
        .request(origin(2), scope(b"db"), None, false, true)
        .is_err());
    assert!(r
        .request(origin(2), scope(b"db"), None, true, false)
        .is_err());
    assert_eq!(r.reader_count(), 1);
    assert_eq!(r.gate_count(), 0);
    let foreign = ReaderId {
        incarnation: old.incarnation + 1,
        ..old
    };
    assert!(r.release_reader(foreign, origin(1), true).is_err());
    r.check_reader(old, origin(1), true).unwrap();
}

#[test]
fn recovery_blocks_reads_until_old_holders_drain_and_restores_exclusion_first() {
    let mut r = registry(0, 8);
    let old = read(&mut r, 1, b"db");
    r.begin_recovery().unwrap();
    assert_eq!(
        r.check_reader(old, origin(1), true).unwrap_err().code,
        ErrorCode::Busy
    );
    let g = r.restore(origin(2), scope(b"db")).unwrap();
    assert_eq!(r.restore(origin(2), scope(b"db")).unwrap(), g);
    assert!(r.finish_recovery().is_err());
    assert!(!r.is_ready());
    assert!(!r.release_reader(old, origin(1), false).unwrap());
    assert!(r.finish_recovery().is_err());
    r.release_reader(old, origin(1), true).unwrap();
    r.finish_recovery().unwrap();
    assert_eq!(r.state(g, origin(2)).unwrap().phase, Phase::Prepared);
    assert_eq!(
        r.acquire_reader(origin(3), scope(b"db"), true).unwrap(),
        ReadAdmission::Blocked
    );
    r.finish(g, origin(2), true).unwrap();
    read(&mut r, 3, b"db");
}

#[test]
fn conflicting_restore_poisoning_cannot_be_cleared_by_partial_cleanup() {
    let mut r = Registry::new(0, 7, 8, 8).unwrap();
    let g = r.restore(origin(1), scope(b"db")).unwrap();
    assert!(r.restore(origin(2), scope(b"db/child")).is_err());
    assert!(!r.is_ready());
    assert!(r.finish_recovery().is_err());
    r.finish(g, origin(1), true).unwrap();
    assert!(r.begin_recovery().is_err());
    assert!(r.finish_recovery().is_err());
    assert!(r.acquire_reader(origin(3), scope(b"other"), true).is_err());
}

#[test]
fn two_owner_pending_admission_keeps_each_original_holder_until_cleanup() {
    let mut left = registry(0, 8);
    let mut right = registry(1, 8);
    let old = read(&mut right, 1, b"db");
    let a = gate(
        left.request(origin(2), scope(b"db"), None, true, true)
            .unwrap(),
    );
    let b = gate(
        right
            .request(origin(2), scope(b"db"), None, true, true)
            .unwrap(),
    );
    assert!(left.state(a, origin(2)).unwrap().granted);
    assert!(!right.state(b, origin(2)).unwrap().granted);
    for r in [&mut left, &mut right] {
        assert_eq!(
            r.acquire_reader(origin(3), scope(b"db"), true).unwrap(),
            ReadAdmission::Blocked
        );
    }
    left.finish(a, origin(2), true).unwrap();
    assert!(!right.finish(b, origin(2), false).unwrap());
    read(&mut left, 3, b"db");
    assert_eq!(
        right.acquire_reader(origin(3), scope(b"db"), true).unwrap(),
        ReadAdmission::Blocked
    );
    right.check_reader(old, origin(1), true).unwrap();
    right.finish(b, origin(2), true).unwrap();
    read(&mut right, 3, b"db");
}

#[test]
fn repeated_recovery_completion_keeps_current_readers_live() {
    let mut r = registry(0, 8);
    let old = read(&mut r, 1, b"db");
    r.finish_recovery().unwrap();
    r.check_reader(old, origin(1), true).unwrap();
    r.begin_recovery().unwrap();
    assert!(r.finish_recovery().is_err());
    r.release_reader(old, origin(1), true).unwrap();
    r.finish_recovery().unwrap();
    read(&mut r, 2, b"db");
}

#[test]
fn source_capabilities_are_bound_to_owner_and_registry_incarnation() {
    let mut source_registry = registry(0, 8);
    let old = read(&mut source_registry, 1, b"db");
    let source = source_registry
        .completed_source(old, origin(1), &scope(b"db"), true, true)
        .unwrap();
    for (owner, incarnation) in [(1, 7), (0, 8)] {
        let mut other = Registry::new(owner, incarnation, 8, 8).unwrap();
        other.finish_recovery().unwrap();
        let local = read(&mut other, 1, b"db");
        assert!(other
            .request(origin(2), scope(b"db"), Some(source.clone()), true, true)
            .is_err());
        assert_eq!(other.gate_count(), 0);
        other.check_reader(local, origin(1), true).unwrap();
    }
}

#[test]
fn granted_exclusion_remembers_source_after_the_source_closes() {
    let mut r = registry(0, 8);
    let old = read(&mut r, 1, b"db");
    let source = r
        .completed_source(old, origin(1), &scope(b"db"), true, true)
        .unwrap();
    let g = gate(
        r.request(origin(2), scope(b"db"), Some(source.clone()), true, true)
            .unwrap(),
    );
    r.release_reader(old, origin(1), true).unwrap();
    assert_eq!(
        r.request(origin(2), scope(b"db"), Some(source), true, true)
            .unwrap(),
        Exclusion::Granted(g)
    );
    assert_eq!(
        r.acquire_reader(origin(1), scope(b"db"), true).unwrap(),
        ReadAdmission::Blocked
    );
    r.prepare(g, origin(2), true, true).unwrap();
    r.finish(g, origin(2), true).unwrap();
    let replacement = read(&mut r, 1, b"db");
    assert_ne!(replacement, old);
}

#[test]
fn recovery_rejects_unprepared_exclusion_even_after_readers_finish() {
    for granted in [false, true] {
        let mut r = registry(0, 8);
        let old = (!granted).then(|| read(&mut r, 1, b"db"));
        let g = gate(
            r.request(origin(2), scope(b"db"), None, true, true)
                .unwrap(),
        );
        if !granted {
            r.uncertain(g, origin(2)).unwrap();
        }
        r.begin_recovery().unwrap();
        assert!(r.restore(origin(2), scope(b"db")).is_err());
        if let Some(old) = old {
            r.release_reader(old, origin(1), true).unwrap();
        }
        r.finish(g, origin(2), true).unwrap();
        assert!(r.finish_recovery().is_err());
    }
}

#[test]
fn recovery_capacity_failure_never_reopens_partial_ownership() {
    let mut r = Registry::new(0, 7, 1, 1).unwrap();
    let g = r.restore(origin(1), scope(b"a")).unwrap();
    assert_eq!(
        r.restore(origin(2), scope(b"b")).unwrap_err().code,
        ErrorCode::Capacity
    );
    r.finish(g, origin(1), true).unwrap();
    assert!(r.finish_recovery().is_err());
    assert!(r.begin_recovery().is_err());
    assert!(!r.is_ready());
}
