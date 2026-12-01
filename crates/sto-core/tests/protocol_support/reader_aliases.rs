use super::*;
use sto_core::protocol::reader_exclusion::{AcquiredReader, AliasReadAdmission};

fn alias(r: &mut Registry, attempt: u64, serial: u64, prefix: &[u8]) -> AcquiredReader {
    match r
        .acquire_alias_reader(origin(attempt), serial, scope(prefix), true)
        .unwrap()
    {
        AliasReadAdmission::Granted(reader) => reader,
        other => panic!("alias reader was not admitted: {other:?}"),
    }
}

#[test]
fn aliases_have_distinct_claims_but_exact_retries_share_their_original_guard() {
    let mut r = registry(0, 8);
    let original = read(&mut r, 1, b"db/");
    let first = alias(&mut r, 1, 1, b"db/");
    let second = alias(&mut r, 1, 2, b"db/");
    let mut stale = origin(1);
    stale.participant_lease += 1;
    assert!(r
        .acquire_alias_reader(stale, 3, scope(b"db/"), true)
        .is_err());
    assert!(r
        .request_alias(stale, 1, scope(b"db/"), None, true, true)
        .is_err());
    assert!(r
        .acquire_alias_reader(origin(1), 3, scope(b"db/"), false)
        .is_err());
    assert!(r
        .request_alias(origin(1), 1, scope(b"db/"), None, true, false)
        .is_err());
    assert_ne!(original, first.id);
    assert_ne!(first.id, second.id);
    assert!(first.newly_acquired && second.newly_acquired);
    assert_eq!(
        alias(&mut r, 1, 1, b"db/"),
        AcquiredReader {
            newly_acquired: false,
            ..first
        }
    );
    assert_eq!(read(&mut r, 1, b"db/"), original);
    assert_eq!(r.reader_count(), 3);
}

#[test]
fn sibling_alias_blocks_commit_and_new_capture_until_its_final_borrower_releases() {
    let mut r = registry(0, 8);
    let original = read(&mut r, 1, b"db/");
    let writer = alias(&mut r, 1, 1, b"db/");
    let sibling = alias(&mut r, 1, 2, b"db/");
    let pending = r
        .request_alias(origin(1), 1, scope(b"db/"), None, true, true)
        .unwrap();
    let g = gate(pending);
    assert_eq!(pending, Exclusion::Pending(g));
    assert!(r.prepare(g, origin(1), true, true).is_err());
    assert_eq!(
        r.acquire_alias_reader(origin(1), 3, scope(b"db/"), true)
            .unwrap(),
        AliasReadAdmission::Blocked
    );
    assert_eq!(alias(&mut r, 1, 2, b"db/").id, sibling.id);
    assert!(r.check_reader(original, origin(1), true).is_ok());
    assert!(r.check_reader(writer.id, origin(1), true).is_ok());
    assert!(!r.release_reader(sibling.id, origin(1), false).unwrap());
    assert_eq!(
        r.advance(g, origin(1), true, true).unwrap(),
        Exclusion::Pending(g)
    );
    assert!(r.release_reader(sibling.id, origin(1), true).unwrap());
    assert_eq!(
        r.request_alias(origin(1), 1, scope(b"db/"), None, true, true)
            .unwrap(),
        Exclusion::Granted(g)
    );
    assert_eq!(
        r.acquire_alias_reader(origin(1), 3, scope(b"db/"), true)
            .unwrap(),
        AliasReadAdmission::Blocked
    );
    r.prepare(g, origin(1), true, true).unwrap();
    assert!(!r.finish(g, origin(1), false).unwrap());
    assert!(r.finish(g, origin(1), true).unwrap());
    assert!(alias(&mut r, 1, 3, b"db/").newly_acquired);
}

#[test]
fn legacy_exclusion_cannot_exempt_an_alias_just_because_origin_matches() {
    let mut r = registry(0, 8);
    read(&mut r, 1, b"db/");
    let sibling = alias(&mut r, 1, 1, b"db/");
    let pending = r
        .request(origin(1), scope(b"db/"), None, true, true)
        .unwrap();
    let g = gate(pending);
    assert_eq!(pending, Exclusion::Pending(g));
    assert_eq!(
        r.acquire_alias_reader(origin(1), 2, scope(b"db/"), true)
            .unwrap(),
        AliasReadAdmission::Blocked
    );
    r.release_reader(sibling.id, origin(1), true).unwrap();
    assert_eq!(
        r.advance(g, origin(1), true, true).unwrap(),
        Exclusion::Granted(g)
    );
}

#[test]
fn alias_exclusion_cannot_change_reader_scope_writer_alias_or_original_authority() {
    let mut r = registry(0, 8);
    let first = alias(&mut r, 1, 1, b"db/");
    let second = alias(&mut r, 1, 2, b"db/");
    assert!(r
        .acquire_alias_reader(origin(1), 0, scope(b"db/"), true)
        .is_err());
    assert!(r
        .acquire_alias_reader(origin(1), 1, scope(b"other/"), true)
        .is_err());
    assert!(r
        .request_alias(origin(1), 1, scope(b"other/"), None, true, true)
        .is_err());
    assert!(r
        .request_alias(origin(1), 99, scope(b"db/"), None, true, true)
        .is_err());
    assert!(r
        .request_alias(origin(1), 1, scope(b"db/"), None, false, true)
        .is_err());
    let g = gate(
        r.request_alias(origin(1), 1, scope(b"db/"), None, true, true)
            .unwrap(),
    );
    assert!(r
        .request_alias(origin(1), 2, scope(b"db/"), None, true, true)
        .is_err());
    assert!(r
        .request(origin(1), scope(b"db/"), None, true, true)
        .is_err());
    assert!(r.release_reader(second.id, origin(2), true).is_err());
    assert!(r.advance(g, origin(2), true, true).is_err());
    assert!(r.check_reader(first.id, origin(1), true).is_ok());
    assert_eq!(r.reader_count(), 2);
    assert_eq!(r.gate_count(), 1);
    assert!(!r.state(g, origin(1)).unwrap().granted);
}

#[test]
fn completed_alias_source_exempts_only_its_exact_reader() {
    let mut r = registry(0, 8);
    let source = alias(&mut r, 1, 1, b"db/");
    let sibling = alias(&mut r, 1, 2, b"db/");
    assert!(r
        .completed_source(source.id, origin(1), &scope(b"db/"), false, true)
        .is_err());
    let completed = r
        .completed_source(source.id, origin(1), &scope(b"db/"), true, true)
        .unwrap();
    alias(&mut r, 2, 1, b"db/");
    let result = r
        .request_alias(origin(2), 1, scope(b"db/"), Some(completed), true, true)
        .unwrap();
    let g = gate(result);
    assert_eq!(result, Exclusion::Pending(g));
    r.release_reader(sibling.id, origin(1), true).unwrap();
    assert_eq!(
        r.advance(g, origin(2), true, true).unwrap(),
        Exclusion::Granted(g)
    );
    assert!(r.check_reader(source.id, origin(1), true).is_ok());
}

#[test]
fn alias_capacity_refusal_preserves_existing_ids_and_never_relabels_a_claim() {
    let mut r = registry(0, 3);
    read(&mut r, 1, b"db/");
    let first = alias(&mut r, 1, 1, b"db/");
    let second = alias(&mut r, 1, 2, b"db/");
    assert_eq!(
        r.acquire_alias_reader(origin(1), 3, scope(b"db/"), true)
            .unwrap(),
        AliasReadAdmission::Capacity
    );
    assert_eq!(alias(&mut r, 1, 1, b"db/").id, first.id);
    assert!(r
        .acquire_alias_reader(origin(1), 2, scope(b"other/"), true)
        .is_err());
    assert_eq!(r.reader_count(), 3);
    r.release_reader(second.id, origin(1), true).unwrap();
    let next = alias(&mut r, 1, 3, b"db/");
    assert!(next.id.serial > second.id.serial);
    assert!(r.check_reader(second.id, origin(1), true).is_err());
}

#[test]
fn recovery_drains_alias_borrowers_and_keeps_durable_exclusion_until_physical_finish() {
    let mut r = registry(0, 8);
    let original = read(&mut r, 1, b"db/");
    let writer = alias(&mut r, 1, 1, b"db/");
    let g = gate(
        r.request_alias(origin(1), 1, scope(b"db/"), None, true, true)
            .unwrap(),
    );
    r.prepare(g, origin(1), true, true).unwrap();
    r.begin_recovery().unwrap();
    assert_eq!(r.restore(origin(1), scope(b"db/")).unwrap(), g);
    assert!(r.check_reader(writer.id, origin(1), true).is_err());
    assert!(r.finish_recovery().is_err());
    r.release_reader(writer.id, origin(1), true).unwrap();
    assert!(r.finish_recovery().is_err());
    r.release_reader(original, origin(1), true).unwrap();
    r.finish_recovery().unwrap();
    assert_eq!(
        r.acquire_alias_reader(origin(2), 1, scope(b"db/"), true)
            .unwrap(),
        AliasReadAdmission::Blocked
    );
    assert!(!r.finish(g, origin(1), false).unwrap());
    r.finish(g, origin(1), true).unwrap();
    assert!(alias(&mut r, 2, 1, b"db/").newly_acquired);
}

#[test]
fn only_overlapping_aliases_block_and_foreign_origin_never_inherits_writer_exemption() {
    let mut r = registry(0, 8);
    alias(&mut r, 1, 1, b"db/");
    alias(&mut r, 1, 2, b"other/");
    let foreign = alias(&mut r, 2, 1, b"db/");
    let g = gate(
        r.request_alias(origin(1), 1, scope(b"db/"), None, true, true)
            .unwrap(),
    );
    assert!(!r.state(g, origin(1)).unwrap().granted);
    let wrong = ReaderId {
        owner: foreign.id.owner + 1,
        ..foreign.id
    };
    assert!(r.release_reader(wrong, origin(2), true).is_err());
    r.release_reader(foreign.id, origin(2), true).unwrap();
    assert_eq!(
        r.advance(g, origin(1), true, true).unwrap(),
        Exclusion::Granted(g)
    );
    assert!(alias(&mut r, 2, 2, b"other/").newly_acquired);
    assert_eq!(
        r.acquire_alias_reader(origin(2), 1, scope(b"db/"), true)
            .unwrap(),
        AliasReadAdmission::Blocked
    );
}
