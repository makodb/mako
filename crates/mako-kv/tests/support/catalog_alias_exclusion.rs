use super::*;
use mako_kv::{
    staged::{Limits, StagedSession},
    ReaderExclusion,
};

fn begin(cluster: &Cluster) -> StagedSession {
    StagedSession::begin_sql_scopes(&cluster.backend, scopes(), Limits::default()).unwrap()
}
fn captured(tx: &mut StagedSession, scope: SqlScope) -> CatalogAlias {
    let AliasCapture::Ready(alias) = tx.capture_catalog_alias(scope).unwrap() else {
        panic!("staged alias capture must be admitted");
    };
    alias
}

#[test]
fn direct_alias_exclusion_distinguishes_siblings_and_rejects_unreserved_handles_locally() {
    let cluster = Cluster::new_sql_tables();
    let mut tx = cluster.backend.begin_sql_scopes(scopes()).unwrap();
    let writer = capture(tx.as_mut(), main());
    let sibling = capture(tx.as_mut(), main());
    let id = tx.id();
    assert_eq!(
        tx.exclude_alias_readers(&writer).unwrap_err().kind(),
        ErrorKind::InvalidArgument
    );
    assert_eq!(
        tx.admit_alias_write(&writer, WriteMode::Reserved).unwrap(),
        WriteAdmission::Admitted
    );
    tx.put_alias(&writer, b"a/row", b"private").unwrap();
    let forged = CatalogAlias::new(id, writer.serial() + 50, main()).unwrap();
    for wrong in [&sibling, &forged] {
        assert_eq!(
            tx.exclude_alias_readers(wrong).unwrap_err().kind(),
            ErrorKind::InvalidArgument
        );
    }
    assert_eq!(
        tx.exclude_alias_readers(&writer).unwrap(),
        ReaderExclusion::Pending
    );
    assert_eq!(
        tx.capture_catalog_alias(main()).unwrap(),
        AliasCapture::Blocked
    );
    assert_eq!(tx.get_alias(&sibling, b"a/row").unwrap(), None);
    assert_eq!(
        tx.get_alias(&writer, b"a/row").unwrap().unwrap(),
        b"private"
    );
    assert_eq!(tx.id(), id);
    tx.rollback().unwrap();
}

#[test]
fn staged_rollback_before_alias_capture_keeps_its_reader_and_global_pending_gate() {
    let cluster = Cluster::new_sql_tables();
    let mut tx = begin(&cluster);
    let writer = captured(&mut tx, main());
    let auxiliary = captured(&mut tx, aux());
    tx.put_alias(&writer, b"a/row", b"outer").unwrap();
    tx.put_alias(&auxiliary, b"z/row", b"other").unwrap();
    let mark = tx.savepoint().unwrap();
    let sibling = captured(&mut tx, main());
    tx.put_alias(&writer, b"a/row", b"inner").unwrap();
    assert_eq!(
        tx.exclude_alias_readers(&writer).unwrap(),
        ReaderExclusion::Pending
    );
    tx.rollback_to(mark).unwrap();
    assert_eq!(
        tx.exclude_alias_readers(&writer).unwrap(),
        ReaderExclusion::Pending
    );
    assert_eq!(
        tx.capture_catalog_alias(main()).unwrap(),
        AliasCapture::Blocked
    );
    assert_eq!(tx.get_alias(&sibling, b"a/row").unwrap(), None);
    assert_eq!(tx.get_alias(&writer, b"a/row").unwrap().unwrap(), b"outer");
    assert_eq!(
        tx.get_alias(&auxiliary, b"z/row").unwrap().unwrap(),
        b"other"
    );
    tx.release(mark).unwrap();
    tx.rollback().unwrap();
}

#[test]
fn retained_alias_keeps_a_foreign_gate_pending_until_its_final_borrower_releases() {
    let cluster = Cluster::new_sql_tables();
    let mut old = cluster.backend.begin_sql_scoped(main()).unwrap();
    let alias = capture(old.as_mut(), main());
    let source = old.export_catalog_alias(&alias).unwrap();
    old.commit().unwrap();
    let borrower = source.clone();
    let mut writer = begin(&cluster);
    let alias = captured(&mut writer, main());
    writer.put_alias(&alias, b"a/row", b"saved").unwrap();
    assert_eq!(
        writer.exclude_alias_readers(&alias).unwrap(),
        ReaderExclusion::Pending
    );
    drop(source);
    assert_eq!(
        writer.exclude_alias_readers(&alias).unwrap(),
        ReaderExclusion::Pending
    );
    assert_eq!(borrower.get(1, b"a/row").unwrap(), None);
    drop(borrower);
    assert_eq!(
        writer.exclude_alias_readers(&alias).unwrap(),
        ReaderExclusion::Granted
    );
    writer.commit().unwrap();
    let mut check = cluster.backend.begin_sql_scoped(main()).unwrap();
    assert_eq!(check.get(1, b"a/row").unwrap().unwrap(), b"saved");
    check.rollback().unwrap();
}

#[test]
fn granted_alias_gate_survives_undo_and_retained_commit_preserves_its_own_base() {
    let cluster = Cluster::new_sql_tables();
    let mut writer = begin(&cluster);
    let main_alias = captured(&mut writer, main());
    let aux_alias = captured(&mut writer, aux());
    writer.put_alias(&main_alias, b"a/row", b"saved").unwrap();
    writer.put_alias(&aux_alias, b"z/row", b"other").unwrap();
    assert_eq!(
        writer.exclude_alias_readers(&main_alias).unwrap(),
        ReaderExclusion::Granted
    );
    let mark = writer.savepoint().unwrap();
    writer.put_alias(&main_alias, b"a/row", b"undo").unwrap();
    writer.rollback_to(mark).unwrap();
    assert_eq!(
        writer.exclude_alias_readers(&main_alias).unwrap(),
        ReaderExclusion::Granted
    );
    let completed = writer.commit_retaining();
    completed.result.unwrap();
    let mut retained = completed.reader.unwrap();
    assert_eq!(
        retained.get_alias(&main_alias, b"a/row").unwrap().unwrap(),
        b"saved"
    );
    assert_eq!(
        retained.get_alias(&aux_alias, b"z/row").unwrap().unwrap(),
        b"other"
    );
    drop(retained);
}

#[test]
fn refused_alias_promotion_keeps_other_catalog_writes_and_savepoints() {
    let cluster = Cluster::new_sql_tables();
    let mut peer = cluster.backend.begin_sql_scoped(main()).unwrap();
    let peer_alias = capture(peer.as_mut(), main());
    assert_eq!(
        peer.admit_alias_write(&peer_alias, WriteMode::Shared)
            .unwrap(),
        WriteAdmission::Admitted
    );
    let mut tx = begin(&cluster);
    let writer = captured(&mut tx, main());
    let auxiliary = captured(&mut tx, aux());
    tx.put_alias(&auxiliary, b"z/row", b"outer").unwrap();
    let mark = tx.savepoint().unwrap();
    tx.put_alias(&auxiliary, b"z/row", b"inner").unwrap();
    assert_eq!(
        tx.exclude_alias_readers(&writer).unwrap_err().kind(),
        ErrorKind::TryAgain
    );
    tx.rollback_to(mark).unwrap();
    assert_eq!(
        tx.get_alias(&auxiliary, b"z/row").unwrap().unwrap(),
        b"outer"
    );
    peer.rollback().unwrap();
    assert_eq!(
        tx.exclude_alias_readers(&writer).unwrap(),
        ReaderExclusion::Granted
    );
    tx.put_alias(&writer, b"a/row", b"main").unwrap();
    tx.commit().unwrap();
}

#[cfg(feature = "test-hooks")]
#[test]
fn lost_alias_exclusive_commit_resolves_once_and_invalidates_retained_exports() {
    let cluster = Cluster::new_sql_tables();
    let mut writer = begin(&cluster);
    let main_alias = captured(&mut writer, main());
    let aux_alias = captured(&mut writer, aux());
    writer.put_alias(&main_alias, b"a/row", b"saved").unwrap();
    writer.put_alias(&aux_alias, b"z/row", b"other").unwrap();
    assert_eq!(
        writer.exclude_alias_readers(&main_alias).unwrap(),
        ReaderExclusion::Granted
    );
    let id = writer.id();
    mako_kv::runtime::drop_next_commit_reply();
    let completed = writer.commit_retaining();
    let error = completed.result.unwrap_err();
    assert_eq!(error.kind(), ErrorKind::UnknownCommit);
    assert_eq!(error.transaction_id(), Some(id));
    assert!(completed.reader.is_none());
    assert_eq!(cluster.backend.resolve(id).unwrap(), Outcome::Commit);
    publish(&cluster, main(), b"a/row", b"later");
    assert_eq!(cluster.backend.resolve(id).unwrap(), Outcome::Commit);
    let mut check = cluster.backend.begin_sql_scopes(scopes()).unwrap();
    assert_eq!(check.get(1, b"a/row").unwrap().unwrap(), b"later");
    assert_eq!(check.get(2, b"z/row").unwrap().unwrap(), b"other");
    check.rollback().unwrap();
}
