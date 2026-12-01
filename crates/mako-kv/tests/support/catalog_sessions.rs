use super::*;
use mako_kv::{
    staged::{Limits, StagedSession},
    Outcome, ReaderExclusion, SqlScope, SqlScopes, SqlWriteModes, WriteAdmission, WriteMode,
};

fn scope(table: u64, prefix: &[u8]) -> SqlScope {
    SqlScope::new(table, prefix.to_vec()).unwrap()
}
fn scopes() -> SqlScopes {
    SqlScopes::new(vec![scope(1, b"a/"), scope(1, b"z/"), scope(2, b"other/")]).unwrap()
}
fn begin(cluster: &Cluster) -> StagedSession {
    StagedSession::begin_sql_scopes(&cluster.backend, scopes(), Limits::default()).unwrap()
}
fn mixed() -> SqlWriteModes {
    SqlWriteModes::new(vec![
        (scope(1, b"a/"), WriteMode::Shared),
        (scope(1, b"z/"), WriteMode::Reserved),
        (scope(2, b"other/"), WriteMode::Shared),
    ])
    .unwrap()
}

#[test]
fn catalog_rows_and_undo_commit_together_across_physical_owners_and_reopen() {
    let cluster = Cluster::new_sql_tables();
    let mut tx = begin(&cluster);
    let id = tx.id();
    tx.admit_catalog_writes(mixed()).unwrap();
    tx.put(1, b"a/row", b"kept-a").unwrap();
    tx.put(2, b"other/row", b"kept-other").unwrap();
    let mark = tx.savepoint().unwrap();
    tx.put(1, b"a/row", b"discard").unwrap();
    tx.put(1, b"z/row", b"discard").unwrap();
    tx.delete(2, b"other/row").unwrap();
    tx.rollback_to(mark).unwrap();
    tx.release(mark).unwrap();
    tx.put(1, b"z/row", b"kept-z").unwrap();
    let completion = tx.commit_retaining();
    completion.result.unwrap();
    assert_eq!(completion.outcome, Some(Outcome::Commit));
    let mut old = completion.reader.unwrap();
    assert_eq!(old.id(), id);
    for (table, key, value) in [
        (1, b"a/row".as_slice(), b"kept-a".as_slice()),
        (1, b"z/row", b"kept-z"),
        (2, b"other/row", b"kept-other"),
    ] {
        assert_eq!(old.get(table, key).unwrap().unwrap(), value);
    }
    assert_eq!(
        old.get(1, b"gap/row").unwrap_err().kind(),
        ErrorKind::InvalidArgument
    );
    drop(old);
    let cluster = cluster.reopen();
    let mut check = begin(&cluster);
    for (table, key, value) in [
        (1, b"a/row".as_slice(), b"kept-a".as_slice()),
        (1, b"z/row", b"kept-z"),
        (2, b"other/row", b"kept-other"),
    ] {
        assert_eq!(check.get(table, key).unwrap().unwrap(), value);
    }
    check.rollback().unwrap();
}

#[test]
fn later_catalog_contention_preserves_private_rows_and_earlier_modes() {
    let cluster = Cluster::new_sql_tables();
    let mut blocker = cluster.backend.begin_sql_scoped(scope(1, b"z/")).unwrap();
    assert_eq!(
        blocker.admit_write_mode(WriteMode::Shared).unwrap(),
        WriteAdmission::Admitted
    );
    let mut tx = begin(&cluster);
    let id = tx.id();
    tx.put(1, b"a/row", b"keep-a").unwrap();
    let mark = tx.savepoint().unwrap();
    tx.put(2, b"other/row", b"discard").unwrap();
    let desired = SqlWriteModes::uniform(&scopes(), WriteMode::Reserved);
    assert_eq!(
        tx.admit_catalog_writes(desired.clone()).unwrap_err().kind(),
        ErrorKind::TryAgain
    );
    assert_eq!(tx.id(), id);
    assert_eq!(tx.get(1, b"a/row").unwrap().unwrap(), b"keep-a");
    assert_eq!(tx.get(2, b"other/row").unwrap().unwrap(), b"discard");
    let mut probe = cluster.backend.begin_sql_scoped(scope(1, b"a/")).unwrap();
    assert_eq!(
        probe.admit_write_mode(WriteMode::Shared).unwrap(),
        WriteAdmission::Admitted
    );
    probe.rollback().unwrap();
    blocker.rollback().unwrap();
    tx.rollback_to(mark).unwrap();
    tx.admit_catalog_writes(desired).unwrap();
    tx.put(1, b"z/row", b"keep-z").unwrap();
    tx.commit().unwrap();
    let mut check = begin(&cluster);
    assert_eq!(check.get(1, b"a/row").unwrap().unwrap(), b"keep-a");
    assert_eq!(check.get(1, b"z/row").unwrap().unwrap(), b"keep-z");
    assert_eq!(check.get(2, b"other/row").unwrap(), None);
    check.rollback().unwrap();
}

#[test]
fn mutation_admission_is_catalog_local_and_unauthorized_requests_leave_the_attempt_usable() {
    let cluster = Cluster::new_sql_tables();
    let mut blocker = cluster.backend.begin_sql_scoped(scope(1, b"z/")).unwrap();
    assert_eq!(
        blocker.admit_write_mode(WriteMode::Reserved).unwrap(),
        WriteAdmission::Admitted
    );
    let mut tx = begin(&cluster);
    tx.put(1, b"a/row", b"kept").unwrap();
    assert_eq!(
        tx.put(1, b"z/row", b"refused").unwrap_err().kind(),
        ErrorKind::TryAgain
    );
    assert_eq!(
        tx.exclude_readers().unwrap_err().kind(),
        ErrorKind::InvalidArgument
    );
    for invalid in [scope(1, b""), scope(1, b"a/narrow/"), scope(2, b"a/")] {
        assert_eq!(
            tx.admit_catalog_writes((invalid, WriteMode::Reserved).into())
                .unwrap_err()
                .kind(),
            ErrorKind::InvalidArgument
        );
    }
    assert_eq!(
        tx.scan(
            1,
            Bound::Included(b"a/".to_vec()),
            Bound::Excluded(b"z0".to_vec()),
            false,
            10
        )
        .unwrap_err()
        .kind(),
        ErrorKind::InvalidArgument
    );
    blocker.rollback().unwrap();
    tx.put(1, b"z/row", b"retry").unwrap();
    tx.commit().unwrap();
    let mut check = cluster.backend.begin_sql_scopes(scopes()).unwrap();
    assert_eq!(check.sql_scope(), None);
    assert_eq!(check.sql_scopes(), Some(scopes()));
    assert_eq!(check.get(1, b"a/row").unwrap().unwrap(), b"kept");
    assert_eq!(check.get(1, b"z/row").unwrap().unwrap(), b"retry");
    check.rollback().unwrap();
}

#[test]
fn mixed_successor_refusals_release_candidates_and_keep_the_exact_old_catalog_view() {
    let cluster = Cluster::new_sql_tables();
    let mut source = begin(&cluster);
    source.put(1, b"a/row", b"old-a").unwrap();
    source.put(2, b"other/row", b"old-other").unwrap();
    let completion = source.commit_retaining();
    completion.result.unwrap();
    let mut old = completion.reader.unwrap();
    let mut blocker = cluster.backend.begin_sql_scoped(scope(1, b"z/")).unwrap();
    assert_eq!(
        blocker.admit_write_mode(WriteMode::Shared).unwrap(),
        WriteAdmission::Admitted
    );
    for _ in 0..6 {
        let error = old.begin_successor_catalogs(mixed()).err().unwrap();
        assert_eq!(error.kind(), ErrorKind::TryAgain);
        assert_ne!(error.transaction_id(), Some(old.id()));
        assert_eq!(old.get(1, b"a/row").unwrap().unwrap(), b"old-a");
        assert_eq!(old.get(2, b"other/row").unwrap().unwrap(), b"old-other");
    }
    blocker.rollback().unwrap();
    let mut next = old.begin_successor_catalogs(mixed()).unwrap();
    next.put(1, b"z/row", b"new-z").unwrap();
    next.put(2, b"other/row", b"new-other").unwrap();
    next.commit().unwrap();
    assert_eq!(old.get(1, b"z/row").unwrap(), None);
    assert_eq!(old.get(2, b"other/row").unwrap().unwrap(), b"old-other");
}

#[test]
fn connection_membership_and_exclusion_select_each_exact_catalog() {
    let cluster = Cluster::new_sql_tables();
    let mut source = begin(&cluster);
    let ours = source.export_connection().unwrap();
    source.rollback().unwrap();
    let mut foreign_source = cluster.backend.begin_sql_scoped(scope(1, b"a/")).unwrap();
    let foreign = foreign_source.export_connection().unwrap();
    foreign_source.rollback().unwrap();
    let mut tx =
        StagedSession::begin_connection_scopes(ours.as_ref(), scopes(), Limits::default()).unwrap();
    assert_eq!(
        tx.exclude_catalog_connections(scope(1, b"z/")).unwrap(),
        ReaderExclusion::Granted
    );
    assert_eq!(
        tx.exclude_catalog_connections(scope(1, b"a/")).unwrap(),
        ReaderExclusion::Pending
    );
    // a's pending connection gate cannot change other/catalog ownership.
    tx.put(2, b"other/row", b"kept").unwrap();
    drop(foreign);
    assert_eq!(
        tx.exclude_catalog_connections(scope(1, b"a/")).unwrap(),
        ReaderExclusion::Granted
    );
    tx.put(1, b"a/row", b"kept-a").unwrap();
    tx.commit().unwrap();
    ours.check().unwrap();
    let mut next = ours.begin_session().unwrap();
    assert_eq!(next.sql_scope(), None);
    assert_eq!(next.sql_scopes(), Some(scopes()));
    assert_eq!(next.get(1, b"a/row").unwrap().unwrap(), b"kept-a");
    assert_eq!(next.get(2, b"other/row").unwrap().unwrap(), b"kept");
    next.rollback().unwrap();
}

#[cfg(feature = "test-hooks")]
#[test]
fn unknown_catalog_commit_resolves_once_without_replaying_either_owner() {
    let cluster = Cluster::new_sql_tables();
    let mut tx = begin(&cluster);
    let id = tx.id();
    tx.admit_catalog_writes(mixed()).unwrap();
    let connection = tx.export_connection().unwrap();
    tx.put(1, b"z/row", b"once-z").unwrap();
    tx.put(2, b"other/row", b"once-other").unwrap();
    mako_kv::runtime::drop_next_commit_reply();
    let completion = tx.commit_retaining();
    let error = completion.result.unwrap_err();
    assert_eq!(error.kind(), ErrorKind::UnknownCommit);
    assert_eq!(error.transaction_id(), Some(id));
    assert!(completion.reader.is_none());
    assert!(connection.check().is_err());
    assert_eq!(cluster.backend.resolve(id).unwrap(), Outcome::Commit);
    let mut later = begin(&cluster);
    later
        .admit_catalog_writes(SqlWriteModes::uniform(&scopes(), WriteMode::Reserved))
        .unwrap();
    assert_eq!(later.get(1, b"z/row").unwrap().unwrap(), b"once-z");
    assert_eq!(later.get(2, b"other/row").unwrap().unwrap(), b"once-other");
    later.put(1, b"z/row", b"later-z").unwrap();
    later.put(2, b"other/row", b"later-other").unwrap();
    later.commit().unwrap();
    assert_eq!(cluster.backend.resolve(id).unwrap(), Outcome::Commit);
    assert!(connection.check().is_err());
    let mut check = begin(&cluster);
    assert_eq!(check.get(1, b"z/row").unwrap().unwrap(), b"later-z");
    assert_eq!(check.get(2, b"other/row").unwrap().unwrap(), b"later-other");
    check.rollback().unwrap();
}
