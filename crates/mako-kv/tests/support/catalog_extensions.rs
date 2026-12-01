use super::*;
use mako_kv::{
    staged::{Limits, StagedSession},
    CatalogAdmission, Outcome, ReaderExclusion, SqlScope, SqlScopes, WriteAdmission, WriteMode,
};
use std::sync::Arc;

fn scope(table: u64, prefix: &[u8]) -> SqlScope {
    SqlScope::new(table, prefix.to_vec()).unwrap()
}
fn main() -> SqlScope {
    scope(1, b"a/")
}
fn extra() -> SqlScope {
    scope(2, b"z/")
}
fn desired() -> SqlScopes {
    SqlScopes::new(vec![main(), extra()]).unwrap()
}
fn begin(cluster: &Cluster) -> StagedSession {
    StagedSession::begin_sql_scoped(&cluster.backend, main(), Limits::default()).unwrap()
}

#[test]
fn late_catalogs_keep_private_rows_savepoints_and_old_connection_capabilities() {
    let cluster = Cluster::new_sql_tables();
    let mut tx = begin(&cluster);
    let id = tx.id();
    let old = tx.export_connection().unwrap();
    tx.put(1, b"a/row", b"kept-a").unwrap();
    let mark = tx.savepoint().unwrap();
    let generation = tx.generation();
    assert_eq!(
        tx.extend_catalog_scopes(desired()).unwrap(),
        CatalogAdmission::Admitted
    );
    assert_eq!(tx.id(), id);
    assert_eq!(tx.generation(), generation);
    let new = tx.export_connection().unwrap();
    assert!(!Arc::ptr_eq(&old, &new));
    tx.put(1, b"a/row", b"discard-a").unwrap();
    tx.put(2, b"z/row", b"discard-z").unwrap();
    tx.rollback_to(mark).unwrap();
    tx.put(2, b"z/row", b"kept-z").unwrap();
    let completion = tx.commit_retaining();
    completion.result.unwrap();
    assert_eq!(completion.outcome, Some(Outcome::Commit));
    let mut retained = completion.reader.unwrap();
    assert_eq!(retained.get(1, b"a/row").unwrap().unwrap(), b"kept-a");
    assert_eq!(retained.get(2, b"z/row").unwrap().unwrap(), b"kept-z");
    for connection in [&old, &new] {
        assert_eq!(connection.outcome().unwrap(), Outcome::Commit);
    }
    let mut old_session = old.begin_session().unwrap();
    assert_eq!(old_session.sql_scopes(), Some(main().into()));
    assert_eq!(
        old_session.get(2, b"z/row").unwrap_err().kind(),
        ErrorKind::InvalidArgument
    );
    old_session.rollback().unwrap();
    let mut new_session = new.begin_session().unwrap();
    assert_eq!(new_session.sql_scopes(), Some(desired()));
    assert_eq!(new_session.get(2, b"z/row").unwrap().unwrap(), b"kept-z");
    new_session.rollback().unwrap();
}

#[test]
fn new_scope_exports_keep_the_original_base_and_every_generation_completes() {
    let cluster = Cluster::new_sql_tables();
    let mut tx = cluster.backend.begin_sql_scoped(main()).unwrap();
    let old = tx.export_read_view().unwrap();
    let old_connection = tx.export_connection().unwrap();
    let mut foreign = cluster.backend.begin_sql_scoped(extra()).unwrap();
    foreign.put(2, b"z/row", b"published-later").unwrap();
    foreign.commit().unwrap();
    assert_eq!(
        tx.extend_catalog_scopes(desired()).unwrap(),
        CatalogAdmission::Admitted
    );
    let new = tx.export_read_view().unwrap();
    let new_connection = tx.export_connection().unwrap();
    assert!(!Arc::ptr_eq(&old, &new));
    assert!(!Arc::ptr_eq(&old_connection, &new_connection));
    assert_eq!(tx.get(2, b"z/row").unwrap(), None);
    assert!(old.check().is_err());
    assert!(new.check().is_err());
    tx.rollback().unwrap();
    assert_eq!(old.outcome().unwrap(), Outcome::Abort);
    assert_eq!(new.outcome().unwrap(), Outcome::Abort);
    assert_eq!(new.get(2, b"z/row").unwrap(), None);
    assert_eq!(
        old.get(2, b"z/row").unwrap_err().kind(),
        ErrorKind::InvalidArgument
    );
    old_connection.check().unwrap();
    new_connection.check().unwrap();
}

#[test]
fn refused_late_scope_preserves_cached_exports_and_can_retry_without_restarting() {
    let cluster = Cluster::new_sql_tables();
    let mut blocker = cluster.backend.begin_sql_scoped(extra()).unwrap();
    assert_eq!(
        blocker.admit_write_mode(WriteMode::Reserved).unwrap(),
        WriteAdmission::Admitted
    );
    assert_eq!(blocker.exclude_readers().unwrap(), ReaderExclusion::Granted);
    let mut tx = begin(&cluster);
    let id = tx.id();
    tx.admit_write_mode(WriteMode::Reserved).unwrap();
    let old = tx.export_connection().unwrap();
    tx.put(1, b"a/row", b"keep").unwrap();
    let mark = tx.savepoint().unwrap();
    tx.put(1, b"a/row", b"discard").unwrap();
    for _ in 0..3 {
        assert_eq!(
            tx.extend_catalog_scopes(desired()).unwrap(),
            CatalogAdmission::Blocked
        );
        assert_eq!(tx.id(), id);
        assert!(Arc::ptr_eq(&old, &tx.export_connection().unwrap()));
        assert_eq!(tx.get(1, b"a/row").unwrap().unwrap(), b"discard");
        assert_eq!(
            tx.get(2, b"z/row").unwrap_err().kind(),
            ErrorKind::InvalidArgument
        );
    }
    blocker.rollback().unwrap();
    tx.rollback_to(mark).unwrap();
    assert_eq!(
        tx.extend_catalog_scopes(desired()).unwrap(),
        CatalogAdmission::Admitted
    );
    tx.put(2, b"z/row", b"retry").unwrap();
    tx.commit().unwrap();
    let mut check = cluster.backend.begin_sql_scopes(desired()).unwrap();
    assert_eq!(check.get(1, b"a/row").unwrap().unwrap(), b"keep");
    assert_eq!(check.get(2, b"z/row").unwrap().unwrap(), b"retry");
    check.rollback().unwrap();
}

#[test]
fn invalid_extensions_preserve_the_live_session_and_same_scope_keeps_export_identity() {
    let cluster = Cluster::new_sql();
    let mut tx = cluster.backend.begin_sql_scoped(main()).unwrap();
    let id = tx.id();
    let old = tx.export_read_view().unwrap();
    assert_eq!(
        tx.extend_catalog_scopes(main().into()).unwrap(),
        CatalogAdmission::Admitted
    );
    assert!(Arc::ptr_eq(&old, &tx.export_read_view().unwrap()));
    for invalid in [
        desired(),
        scope(1, b"").into(),
        scope(1, b"a/narrow/").into(),
        scope(1, b"else/").into(),
    ] {
        let error = tx.extend_catalog_scopes(invalid).unwrap_err();
        assert_eq!(error.transaction_id(), Some(id));
        assert_eq!(tx.sql_scopes(), Some(main().into()));
        assert!(Arc::ptr_eq(&old, &tx.export_read_view().unwrap()));
    }
    tx.put(1, b"a/row", b"healthy").unwrap();
    tx.commit().unwrap();
    assert_eq!(old.outcome().unwrap(), Outcome::Commit);
}

#[cfg(feature = "test-hooks")]
#[test]
fn lost_completion_fails_every_old_and_extended_export_after_original_resolution() {
    let cluster = Cluster::new_sql_tables();
    let mut tx = cluster.backend.begin_sql_scoped(main()).unwrap();
    let id = tx.id();
    let old = tx.export_read_view().unwrap();
    let old_connection = tx.export_connection().unwrap();
    assert_eq!(
        tx.extend_catalog_scopes(desired()).unwrap(),
        CatalogAdmission::Admitted
    );
    let new = tx.export_read_view().unwrap();
    let new_connection = tx.export_connection().unwrap();
    assert_eq!(
        tx.admit_write_mode(WriteMode::Shared).unwrap(),
        WriteAdmission::Admitted
    );
    tx.put(1, b"a/row", b"once-a").unwrap();
    tx.put(2, b"z/row", b"once-z").unwrap();
    mako_kv::runtime::drop_next_commit_reply();
    let error = tx.commit().unwrap_err();
    assert_eq!(error.kind(), ErrorKind::UnknownCommit);
    assert_eq!(error.transaction_id(), Some(id));
    for _ in 0..2 {
        assert!(old.check().is_err());
        assert!(new.check().is_err());
        assert!(old_connection.check().is_err());
        assert!(new_connection.check().is_err());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        loop {
            match cluster.backend.resolve(id) {
                Ok(outcome) => {
                    assert_eq!(outcome, Outcome::Commit);
                    break;
                }
                Err(error)
                    if error.kind() == ErrorKind::Busy && std::time::Instant::now() < deadline =>
                {
                    assert_eq!(error.transaction_id(), Some(id));
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                Err(error) => panic!("resolve original extension: {error}"),
            }
        }
    }
    let mut check = cluster.backend.begin_sql_scopes(desired()).unwrap();
    assert_eq!(check.get(1, b"a/row").unwrap().unwrap(), b"once-a");
    assert_eq!(check.get(2, b"z/row").unwrap().unwrap(), b"once-z");
    check.rollback().unwrap();
}
