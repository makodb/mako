use super::*;
use mako_kv::{
    staged::{Limits, StagedSession},
    ConnectionLease, ReaderExclusion,
};
use std::sync::Arc;

fn begin(cluster: &Cluster) -> StagedSession {
    StagedSession::begin_sql_scopes(&cluster.backend, scopes(), Limits::default()).unwrap()
}
fn staged_alias(tx: &mut StagedSession, scope: SqlScope) -> CatalogAlias {
    let AliasCapture::Ready(alias) = tx.capture_catalog_alias(scope).unwrap() else {
        panic!("alias")
    };
    alias
}
fn member(cluster: &Cluster, scope: SqlScope) -> Arc<dyn ConnectionLease> {
    let mut tx = cluster.backend.begin_sql_scoped(scope.clone()).unwrap();
    let alias = capture(tx.as_mut(), scope);
    let source = tx.export_alias_connection(&alias).unwrap();
    tx.rollback().unwrap();
    source.check().unwrap();
    source
}

#[test]
fn duplicate_membership_blocks_the_bound_alias_through_global_undo_until_final_release() {
    let cluster = Cluster::new_sql_tables();
    let mut seed = begin(&cluster);
    let first = staged_alias(&mut seed, main());
    let sibling = staged_alias(&mut seed, main());
    let own = seed.export_alias_connection(&first).unwrap();
    assert!(Arc::ptr_eq(
        &own,
        &seed.export_alias_connection(&first).unwrap()
    ));
    let sibling = seed.export_alias_connection(&sibling).unwrap();
    assert_eq!(own.check().unwrap_err().kind(), ErrorKind::Busy);
    seed.commit().unwrap();
    let borrower = sibling.clone();
    let mut tx = begin(&cluster);
    let id = tx.id();
    let first = staged_alias(&mut tx, main());
    let second = staged_alias(&mut tx, aux());
    tx.bind_alias_connection(&first, own.clone()).unwrap();
    tx.put_alias(&first, b"a/row", b"outer").unwrap();
    tx.put_alias(&second, b"z/row", b"auxiliary").unwrap();
    let mark = tx.savepoint().unwrap();
    tx.put_alias(&first, b"a/row", b"undo").unwrap();
    assert_eq!(
        tx.exclude_alias_connections(&first).unwrap(),
        ReaderExclusion::Pending
    );
    tx.rollback_to(mark).unwrap();
    drop(sibling);
    assert_eq!(
        tx.exclude_alias_connections(&first).unwrap(),
        ReaderExclusion::Pending
    );
    assert_eq!(tx.get_alias(&first, b"a/row").unwrap().unwrap(), b"outer");
    assert_eq!(
        tx.get_alias(&second, b"z/row").unwrap().unwrap(),
        b"auxiliary"
    );
    drop(borrower);
    assert_eq!(
        tx.exclude_alias_connections(&first).unwrap(),
        ReaderExclusion::Granted
    );
    assert_eq!(
        tx.capture_catalog_alias(main()).unwrap(),
        AliasCapture::Blocked
    );
    tx.release(mark).unwrap();
    assert_eq!(tx.id(), id);
    tx.commit().unwrap();
    own.check().unwrap();
    drop(own);
    let mut check = cluster.backend.begin_sql_scopes(scopes()).unwrap();
    assert_eq!(check.get(1, b"a/row").unwrap().unwrap(), b"outer");
    assert_eq!(check.get(2, b"z/row").unwrap().unwrap(), b"auxiliary");
    check.rollback().unwrap();
}

#[test]
fn alias_membership_uses_fresh_data_and_rejects_pending_or_changed_sources_locally() {
    let cluster = Cluster::new_sql_tables();
    let foreign = Cluster::new_sql_tables();
    let own = member(&cluster, main());
    let wrong_scope = member(&cluster, aux());
    let wrong_runtime = member(&foreign, main());
    let replacement = member(&cluster, main());
    let mut pending_tx = cluster.backend.begin_sql_scoped(main()).unwrap();
    let pending_alias = capture(pending_tx.as_mut(), main());
    let pending = pending_tx.export_alias_connection(&pending_alias).unwrap();
    publish(&cluster, main(), b"a/row", b"fresh");
    let mut tx = cluster.backend.begin_sql_scopes(scopes()).unwrap();
    let alias = capture(tx.as_mut(), main());
    for source in [wrong_scope.clone(), wrong_runtime.clone()] {
        assert_eq!(
            tx.bind_alias_connection(&alias, source).unwrap_err().kind(),
            ErrorKind::InvalidArgument
        );
    }
    assert_eq!(
        tx.bind_alias_connection(&alias, pending)
            .unwrap_err()
            .kind(),
        ErrorKind::Busy
    );
    assert_eq!(
        tx.exclude_alias_connections(&alias).unwrap_err().kind(),
        ErrorKind::InvalidArgument
    );
    assert_eq!(tx.get_alias(&alias, b"a/row").unwrap().unwrap(), b"fresh");
    tx.bind_alias_connection(&alias, own.clone()).unwrap();
    assert_eq!(
        tx.bind_alias_connection(&alias, replacement.clone())
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidArgument
    );
    assert_eq!(
        tx.admit_alias_write(&alias, WriteMode::Reserved).unwrap(),
        WriteAdmission::Admitted
    );
    tx.bind_alias_connection(&alias, own.clone()).unwrap();
    tx.rollback().unwrap();
    pending_tx.rollback().unwrap();
    own.check().unwrap();
    replacement.check().unwrap();
}

#[test]
fn later_alias_connection_binding_preserves_an_earlier_catalog_writer() {
    let cluster = Cluster::new_sql_tables();
    let source = member(&cluster, aux());
    let mut tx = begin(&cluster);
    let first = staged_alias(&mut tx, main());
    tx.put_alias(&first, b"a/row", b"main").unwrap();
    let second = staged_alias(&mut tx, aux());
    tx.bind_alias_connection(&second, source.clone()).unwrap();
    tx.put_alias(&second, b"z/row", b"auxiliary").unwrap();
    assert_eq!(
        tx.exclude_alias_connections(&second).unwrap(),
        ReaderExclusion::Granted
    );
    tx.commit().unwrap();
    source.check().unwrap();
    let mut check = cluster.backend.begin_sql_scopes(scopes()).unwrap();
    assert_eq!(check.get(1, b"a/row").unwrap().unwrap(), b"main");
    assert_eq!(check.get(2, b"z/row").unwrap().unwrap(), b"auxiliary");
    check.rollback().unwrap();
}

#[test]
fn connection_gate_requires_the_exact_writer_alias_and_keeps_its_own_export() {
    let cluster = Cluster::new_sql_tables();
    let mut tx = cluster.backend.begin_sql_scopes(scopes()).unwrap();
    let alias = capture(tx.as_mut(), main());
    let separate = capture(tx.as_mut(), aux());
    let own = tx.export_alias_connection(&alias).unwrap();
    let separate_member = tx.export_alias_connection(&separate).unwrap();
    assert_eq!(
        tx.admit_alias_write(&alias, WriteMode::Reserved).unwrap(),
        WriteAdmission::Admitted
    );
    for invalid in [
        separate,
        CatalogAlias::new(tx.id(), alias.serial() + 20, main()).unwrap(),
    ] {
        assert_eq!(
            tx.exclude_alias_connections(&invalid).unwrap_err().kind(),
            ErrorKind::InvalidArgument
        );
    }
    assert_eq!(
        tx.exclude_alias_connections(&alias).unwrap(),
        ReaderExclusion::Granted
    );
    tx.put_alias(&alias, b"a/row", b"saved").unwrap();
    tx.commit().unwrap();
    assert_eq!(own.outcome().unwrap(), Outcome::Commit);
    separate_member.check().unwrap();
}

#[cfg(feature = "test-hooks")]
#[test]
fn lost_alias_connection_completion_invalidates_exports_and_resolves_without_replay() {
    let cluster = Cluster::new_sql_tables();
    let mut tx = begin(&cluster);
    let alias = staged_alias(&mut tx, main());
    let separate = staged_alias(&mut tx, aux());
    let own = tx.export_alias_connection(&alias).unwrap();
    let separate_member = tx.export_alias_connection(&separate).unwrap();
    tx.put_alias(&alias, b"a/row", b"saved").unwrap();
    tx.put_alias(&separate, b"z/row", b"auxiliary").unwrap();
    assert_eq!(
        tx.exclude_alias_connections(&alias).unwrap(),
        ReaderExclusion::Granted
    );
    let id = tx.id();
    mako_kv::runtime::drop_next_commit_reply();
    let error = tx.commit().unwrap_err();
    assert_eq!(error.kind(), ErrorKind::UnknownCommit);
    assert_eq!(error.transaction_id(), Some(id));
    assert!(own.check().is_err());
    assert!(separate_member.check().is_err());
    assert_eq!(cluster.backend.resolve(id).unwrap(), Outcome::Commit);
    publish(&cluster, main(), b"a/row", b"later");
    assert_eq!(cluster.backend.resolve(id).unwrap(), Outcome::Commit);
    assert!(own.check().is_err());
    let mut check = cluster.backend.begin_sql_scopes(scopes()).unwrap();
    assert_eq!(check.get(1, b"a/row").unwrap().unwrap(), b"later");
    assert_eq!(check.get(2, b"z/row").unwrap().unwrap(), b"auxiliary");
    check.rollback().unwrap();
}
