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
