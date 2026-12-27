use super::*;
use mako_kv::staged::{Limits, StagedSession};

fn begin(cluster: &Cluster) -> StagedSession {
    StagedSession::begin_sql_scopes(&cluster.backend, scopes(), Limits::default()).unwrap()
}

fn captured(tx: &mut StagedSession, scope: SqlScope) -> CatalogAlias {
    let AliasCapture::Ready(alias) = tx.capture_catalog_alias(scope).unwrap() else {
        panic!("catalog alias must be admitted");
    };
    alias
}

#[test]
fn snapshot_identity_survives_completion_without_retaining_reader_exclusion() {
    let cluster = Cluster::new_sql_tables();
    publish(&cluster, main(), b"a/row", b"old");
    let mut old = cluster.backend.begin_sql_scoped(main()).unwrap();
    let old_alias = capture(old.as_mut(), main());
    let original = old.catalog_snapshot(&old_alias).unwrap();
    let mut same = cluster.backend.begin_sql_scoped(main()).unwrap();
    let same_alias = capture(same.as_mut(), main());
    assert_eq!(same.catalog_snapshot(&same_alias).unwrap(), original);
    same.rollback().unwrap();
    publish(&cluster, main(), b"a/row", b"fresh");
    assert_eq!(old.catalog_snapshot(&old_alias).unwrap(), original);
    assert_eq!(old.get_alias(&old_alias, b"a/row").unwrap().unwrap(), b"old");
    old.rollback().unwrap();
    let mut next = cluster.backend.begin_sql_scoped(main()).unwrap();
    let next_alias = capture(next.as_mut(), main());
    assert_ne!(next.catalog_snapshot(&next_alias).unwrap(), original);
    assert_eq!(next.admit_alias_write(&next_alias, WriteMode::Reserved).unwrap(), WriteAdmission::Admitted);
    assert_eq!(next.exclude_alias_readers(&next_alias).unwrap(), mako_kv::ReaderExclusion::Granted);
    assert_eq!(next.get_alias(&next_alias, b"a/row").unwrap().unwrap(), b"fresh");
    next.rollback().unwrap();
}

#[test]
fn snapshot_identity_checks_remote_authority() {
    let mut cluster = Cluster::new_sql_tables();
    publish(&cluster, main(), b"a/row", b"old");
    let mut tx = cluster.backend.begin_sql_scoped(main()).unwrap();
    let alias = capture(tx.as_mut(), main());
    let snapshot = tx.catalog_snapshot(&alias).unwrap();
    let id = tx.id();
    cluster.restart_peer();
    // A cached identity must not bypass the authority check for the live
    // transaction, even when no data object needs to be fetched remotely.
    let error = tx.catalog_snapshot(&alias).unwrap_err();
    assert_eq!(error.transaction_id(), Some(id));
    assert_eq!(tx.get_alias(&alias, b"a/row").unwrap_err().transaction_id(), Some(id));
    assert_eq!(tx.catalog_snapshot(&alias).unwrap_err().transaction_id(), Some(id));
    if let Err(cleanup) = tx.rollback() {
        assert_eq!(cleanup.transaction_id(), Some(id));
    }
    let mut next = cluster.backend.begin_sql_scoped(main()).unwrap();
    let next_alias = capture(next.as_mut(), main());
    assert_ne!(next.catalog_snapshot(&next_alias).unwrap(), snapshot);
    next.rollback().unwrap();
}

#[test]
fn validation_preserves_old_snapshot_private_writes_and_savepoint() {
    let cluster = Cluster::new_sql_tables();
    publish(&cluster, main(), b"a/row", b"old");
    let mut tx = begin(&cluster);
    let first = captured(&mut tx, main());
    let second = captured(&mut tx, aux());
    let mark = tx.savepoint().unwrap();
    tx.put_alias(&second, b"z/row", b"private").unwrap();
    publish(&cluster, main(), b"a/row", b"fresh");
    let generation = tx.generation();
    assert!(tx.validate_catalog_alias(&first).unwrap());
    assert!(tx.validate_catalog_alias(&second).unwrap());
    assert_eq!(tx.generation(), generation);
    assert_eq!(tx.get_alias(&first, b"a/row").unwrap().unwrap(), b"old");
    assert_eq!(tx.get_alias(&second, b"z/row").unwrap().unwrap(), b"private");
    tx.rollback_to(mark).unwrap();
    tx.release(mark).unwrap();
    assert_eq!(tx.get_alias(&second, b"z/row").unwrap(), None);
    assert!(tx.validate_catalog_alias(&first).unwrap());
    assert_eq!(tx.get_alias(&first, b"a/row").unwrap().unwrap(), b"old");
    tx.rollback().unwrap();
}

#[test]
fn validation_rejects_changed_handles_and_preserves_the_original_capture() {
    let cluster = Cluster::new_sql_tables();
    publish(&cluster, main(), b"a/row", b"old");
    let mut tx = cluster.backend.begin_sql_scopes(scopes()).unwrap();
    let alias = capture(tx.as_mut(), main());
    let mut foreign = cluster.backend.begin_sql_scopes(scopes()).unwrap();
    let other = capture(foreign.as_mut(), main());
    let changed_scope = CatalogAlias::new(tx.id(), alias.serial(), aux()).unwrap();
    let uncaptured = CatalogAlias::new(tx.id(), alias.serial() + 1, main()).unwrap();
    for invalid in [other, changed_scope, uncaptured] {
        assert_eq!(
            tx.validate_catalog_alias(&invalid).unwrap_err().kind(),
            ErrorKind::InvalidArgument
        );
    }
    assert!(tx.validate_catalog_alias(&alias).unwrap());
    assert_eq!(tx.get_alias(&alias, b"a/row").unwrap().unwrap(), b"old");
    foreign.rollback().unwrap();
    tx.rollback().unwrap();
}

#[test]
fn validation_checks_remote_authority_even_for_local_private_values() {
    let mut cluster = Cluster::new_sql_tables();
    publish(&cluster, main(), b"a/row", b"old");
    let mut tx = begin(&cluster);
    let alias = captured(&mut tx, main());
    tx.put_alias(&alias, b"a/row", b"private").unwrap();
    let id = tx.id();
    cluster.restart_peer();
    // A private get reaches neither participant. Validation must still check
    // the original remote participant and poison further private reads.
    assert_eq!(tx.get_alias(&alias, b"a/row").unwrap().unwrap(), b"private");
    let error = tx.validate_catalog_alias(&alias).unwrap_err();
    assert_eq!(error.transaction_id(), Some(id));
    assert_eq!(tx.get_alias(&alias, b"a/row").unwrap_err().transaction_id(), Some(id));
    assert_eq!(tx.validate_catalog_alias(&alias).unwrap_err().transaction_id(), Some(id));
    if let Err(cleanup) = tx.rollback() {
        assert_eq!(cleanup.transaction_id(), Some(id));
    }
}

#[test]
fn validation_declines_inherited_alias_without_replacing_its_snapshot() {
    let cluster = Cluster::new_sql_tables();
    publish(&cluster, main(), b"a/row", b"old");
    let mut tx = begin(&cluster);
    let alias = captured(&mut tx, main());
    let completion = tx.commit_retaining();
    completion.result.unwrap();
    let mut retained = completion.reader.unwrap();
    publish(&cluster, main(), b"a/row", b"fresh");
    let mut next = retained.begin_alias_reader().unwrap();
    let inherited = next.successor_alias(&alias).unwrap();
    let generation = next.generation();
    assert!(!next.validate_catalog_alias(&inherited).unwrap());
    assert_eq!(next.generation(), generation);
    assert_eq!(next.get_alias(&inherited, b"a/row").unwrap().unwrap(), b"old");
    next.rollback().unwrap();
}
