use super::*;
use sto_core::protocol::{
    reader_exclusion::{AcquiredReader, ReadSetAdmission},
    scope_set::ScopeSet,
};

fn scopes(prefixes: &[&[u8]]) -> ScopeSet {
    ScopeSet::new(prefixes.iter().map(|prefix| scope(prefix)).collect()).unwrap()
}
fn admitted(result: ReadSetAdmission) -> Vec<AcquiredReader> {
    let ReadSetAdmission::Granted(readers) = result else {
        panic!("set was refused: {result:?}")
    };
    readers
}

#[test]
fn a_later_exclusion_refuses_the_entire_set_without_leaking_claims() {
    let mut r = registry(0, 8);
    let old = read(&mut r, 1, b"b/");
    let g = gate(
        r.request(origin(2), scope(b"z/"), None, true, true)
            .unwrap(),
    );
    let requested = scopes(&[b"a/", b"b/", b"z/"]);
    assert_eq!(
        r.acquire_readers(origin(1), &requested, true).unwrap(),
        ReadSetAdmission::Blocked
    );
    assert_eq!(r.reader_count(), 1);
    r.check_reader(old, origin(1), true).unwrap();
    assert!(r.finish(g, origin(2), true).unwrap());
    let readers = admitted(r.acquire_readers(origin(1), &requested, true).unwrap());
    assert_eq!(
        readers[1],
        AcquiredReader {
            id: old,
            newly_acquired: false
        }
    );
    assert!(readers[0].newly_acquired && readers[2].newly_acquired);
    assert_eq!(readers[0].id.serial, g.serial + 1);
    assert_eq!(r.reader_count(), 3);
}

#[test]
fn capacity_refusal_preserves_original_reader_and_allocation() {
    let mut r = registry(0, 2);
    let old = read(&mut r, 1, b"b/");
    assert_eq!(
        r.acquire_readers(origin(1), &scopes(&[b"a/", b"b/", b"z/"]), true)
            .unwrap(),
        ReadSetAdmission::Capacity
    );
    assert_eq!(r.reader_count(), 1);
    r.check_reader(old, origin(1), true).unwrap();
    let readers = admitted(
        r.acquire_readers(origin(1), &scopes(&[b"a/", b"b/"]), true)
            .unwrap(),
    );
    assert_eq!(readers[0].id.serial, old.serial + 1);
    assert_eq!(readers[1].id, old);
    let retried = admitted(
        r.acquire_readers(origin(1), &scopes(&[b"b/", b"a/"]), true)
            .unwrap(),
    );
    assert_eq!(
        retried.iter().map(|r| r.id).collect::<Vec<_>>(),
        readers.iter().map(|r| r.id).collect::<Vec<_>>()
    );
    assert!(retried.iter().all(|r| !r.newly_acquired));
}

#[test]
fn exact_reentry_under_a_pending_gate_keeps_the_original_identity() {
    let mut r = registry(0, 8);
    let old = read(&mut r, 1, b"a/");
    let g = gate(
        r.request(origin(2), scope(b"a/"), None, true, true)
            .unwrap(),
    );
    let readers = admitted(
        r.acquire_readers(origin(1), &scopes(&[b"a/", b"z/"]), true)
            .unwrap(),
    );
    assert_eq!(
        readers[0],
        AcquiredReader {
            id: old,
            newly_acquired: false
        }
    );
    assert!(readers[1].newly_acquired);
    assert_eq!(
        r.acquire_readers(origin(3), &scopes(&[b"a/", b"z/"]), true)
            .unwrap(),
        ReadSetAdmission::Blocked
    );
    assert_eq!(
        r.advance(g, origin(2), true, true).unwrap(),
        Exclusion::Pending(g)
    );
    r.release_reader(old, origin(1), true).unwrap();
    assert_eq!(
        r.advance(g, origin(2), true, true).unwrap(),
        Exclusion::Granted(g)
    );
    r.check_reader(readers[1].id, origin(1), true).unwrap();
}

#[test]
fn changed_origin_authority_and_recovery_never_publish_partial_sets() {
    let mut r = registry(0, 8);
    let old = read(&mut r, 1, b"b/");
    let requested = scopes(&[b"a/", b"b/", b"z/"]);
    for change in [0, 1, 2] {
        let mut fork = origin(1);
        match change {
            0 => fork.participant_lease += 1,
            1 => fork.term += 1,
            _ => fork.transaction.attempt = 0,
        }
        assert!(r.acquire_readers(fork, &requested, true).is_err());
        assert_eq!(r.reader_count(), 1);
    }
    assert!(r.acquire_readers(origin(1), &requested, false).is_err());
    r.begin_recovery().unwrap();
    assert_eq!(
        r.acquire_readers(origin(1), &requested, true)
            .unwrap_err()
            .code,
        ErrorCode::Busy
    );
    assert_eq!(r.reader_count(), 1);
    assert!(r.release_reader(old, origin(1), true).unwrap());
    r.finish_recovery().unwrap();
    assert_eq!(
        admitted(r.acquire_readers(origin(1), &requested, true).unwrap()).len(),
        3
    );
}

#[test]
fn another_owner_refusing_extension_retracts_only_new_claims() {
    let mut left = registry(0, 8);
    let mut right = registry(1, 8);
    let a = read(&mut left, 1, b"main/");
    let b = read(&mut right, 1, b"main/");
    let g = gate(
        right
            .request(origin(2), scope(b"other/"), None, true, true)
            .unwrap(),
    );
    let desired = scopes(&[b"main/", b"other/"]);
    let readers = admitted(left.acquire_readers(origin(1), &desired, true).unwrap());
    assert_eq!(
        right.acquire_readers(origin(1), &desired, true).unwrap(),
        ReadSetAdmission::Blocked
    );
    for reader in readers.into_iter().filter(|reader| reader.newly_acquired) {
        assert!(left.release_reader(reader.id, origin(1), true).unwrap());
    }
    assert_eq!((left.reader_count(), right.reader_count()), (1, 1));
    left.check_reader(a, origin(1), true).unwrap();
    right.check_reader(b, origin(1), true).unwrap();
    assert!(right.finish(g, origin(2), true).unwrap());
    assert_eq!(
        admitted(left.acquire_readers(origin(1), &desired, true).unwrap())[0].id,
        a
    );
    assert_eq!(
        admitted(right.acquire_readers(origin(1), &desired, true).unwrap())[0].id,
        b
    );
}

#[test]
fn separate_tables_and_prefix_gaps_keep_independent_exclusion() {
    let mut r = registry(0, 8);
    let g = gate(
        r.request(origin(2), scope(b"middle/"), None, true, true)
            .unwrap(),
    );
    let requested = ScopeSet::new(vec![
        scope(&[255, 255]),
        Scope::new(2, vec![]).unwrap(),
        scope(b"a/"),
    ])
    .unwrap();
    let readers = admitted(r.acquire_readers(origin(1), &requested, true).unwrap());
    for (reader, scope) in readers.iter().zip(requested.as_slice()) {
        assert_eq!(r.check_reader(reader.id, origin(1), true).unwrap(), scope);
        assert!(reader.newly_acquired);
    }
    assert_eq!(
        r.advance(g, origin(2), true, true).unwrap(),
        Exclusion::Granted(g)
    );
    assert_eq!(r.reader_count(), 3);
    assert_eq!(
        r.acquire_readers(origin(3), &ScopeSet::from(scope(b"")), true)
            .unwrap(),
        ReadSetAdmission::Blocked
    );
    assert_eq!(r.reader_count(), 3);
}
