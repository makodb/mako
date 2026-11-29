use super::*;
use mako_kv::{
    staged::{Limits, StagedSession},
    Outcome, ReaderExclusion, SqlScope, WriteMode,
};

fn scope() -> SqlScope {
    SqlScope::new(1, b"db/".to_vec()).unwrap()
}
fn begin(cluster: &Cluster) -> StagedSession {
    StagedSession::begin_sql_scoped(&cluster.backend, scope(), Limits::default()).unwrap()
}

#[test]
fn pending_reader_exclusion_keeps_private_effects_and_marks_across_both_owners() {
    let cluster = Cluster::new_sql();
    let mut old = begin(&cluster);
    assert_eq!(old.get(1, b"db/a").unwrap(), None);
    let mut writer = begin(&cluster);
    let id = writer.id();
    writer.put(1, b"db/a", b"private").unwrap();
    let mark = writer.savepoint().unwrap();
    assert_eq!(writer.exclude_readers().unwrap(), ReaderExclusion::Pending);
    assert_eq!(writer.id(), id);
    assert_eq!(writer.get(1, b"db/a").unwrap(), Some(b"private".to_vec()));
    assert_eq!(old.get(1, b"db/a").unwrap(), None);
    let error = StagedSession::begin_sql_scoped(&cluster.backend, scope(), Limits::default())
        .err()
        .unwrap();
    assert_eq!(error.kind(), ErrorKind::Busy);
    let mut other = StagedSession::begin_sql_scoped(
        &cluster.backend,
        SqlScope::new(1, b"other/".to_vec()).unwrap(),
        Limits::default(),
    )
    .unwrap();
    assert_eq!(other.get(1, b"other/a").unwrap(), None);
    other.rollback().unwrap();
    old.commit().unwrap();
    assert_eq!(writer.exclude_readers().unwrap(), ReaderExclusion::Granted);
    writer.put(1, b"db/a", b"undo").unwrap();
    writer.rollback_to(mark).unwrap();
    writer.release(mark).unwrap();
    assert_eq!(writer.exclude_readers().unwrap(), ReaderExclusion::Granted);
    writer.commit().unwrap();
    let mut check = begin(&cluster);
    assert_eq!(check.get(1, b"db/a").unwrap(), Some(b"private".to_vec()));
    check.rollback().unwrap();
}

#[test]
fn completed_source_transfers_exact_exemption_to_its_reserved_successor() {
    let cluster = Cluster::new_sql();
    let completed = begin(&cluster).commit_retaining();
    completed.result.unwrap();
    let mut old = completed.reader.unwrap();
    let foreign = begin(&cluster);
    let mut candidate = old.begin_successor_mode(WriteMode::Reserved).unwrap();
    assert_ne!(candidate.id(), old.id());
    assert_eq!(
        candidate.exclude_readers().unwrap(),
        ReaderExclusion::Pending
    );
    foreign.rollback().unwrap();
    assert_eq!(
        candidate.exclude_readers().unwrap(),
        ReaderExclusion::Granted
    );
    assert_eq!(old.get(1, b"db/a").unwrap(), None);
    candidate.put(1, b"db/a", b"new").unwrap();
    candidate.commit().unwrap();
    assert_eq!(old.get(1, b"db/a").unwrap(), None);
    drop(old);
    let mut check = begin(&cluster);
    assert_eq!(check.get(1, b"db/a").unwrap(), Some(b"new".to_vec()));
    check.rollback().unwrap();
}

#[cfg(feature = "test-hooks")]
#[test]
fn lost_exclusive_commit_reply_resolves_original_identity_without_replaying_rows() {
    let cluster = Cluster::new_sql();
    let mut writer = begin(&cluster);
    let id = writer.id();
    assert_eq!(writer.exclude_readers().unwrap(), ReaderExclusion::Granted);
    writer.put(1, b"db/a", b"committed").unwrap();
    mako_kv::runtime::drop_next_commit_reply();
    let result = writer.commit_retaining();
    let error = result.result.unwrap_err();
    assert_eq!(error.kind(), ErrorKind::UnknownCommit);
    assert_eq!(error.transaction_id(), Some(id));
    assert!(result.reader.is_none());
    assert_eq!(cluster.backend.resolve(id).unwrap(), Outcome::Commit);
    let mut later = begin(&cluster);
    assert_eq!(later.exclude_readers().unwrap(), ReaderExclusion::Granted);
    assert_eq!(later.get(1, b"db/a").unwrap(), Some(b"committed".to_vec()));
    later.put(1, b"db/a", b"later").unwrap();
    later.commit().unwrap();
    assert_eq!(cluster.backend.resolve(id).unwrap(), Outcome::Commit);
    let mut check = begin(&cluster);
    assert_eq!(check.get(1, b"db/a").unwrap(), Some(b"later".to_vec()));
    check.rollback().unwrap();
}
