use super::*;
use mako_kv::{
    AliasCapture, CatalogAdmission, CatalogAlias, Outcome, Session, SqlScope, SqlScopes,
    WriteAdmission, WriteMode,
};
#[path = "catalog_alias_staging.rs"]
mod staging;
#[path = "catalog_alias_retained.rs"]
mod retained;
#[path = "catalog_alias_connections.rs"]
mod connections;
#[path = "catalog_alias_successors.rs"]
mod successors;
#[path = "catalog_alias_validation.rs"]
mod validation;

fn main() -> SqlScope {
    SqlScope::new(1, b"a/".to_vec()).unwrap()
}
fn aux() -> SqlScope {
    SqlScope::new(2, b"z/".to_vec()).unwrap()
}
fn scopes() -> SqlScopes {
    SqlScopes::new(vec![main(), aux()]).unwrap()
}
fn capture(tx: &mut dyn Session, scope: SqlScope) -> CatalogAlias {
    let AliasCapture::Ready(alias) = tx.capture_catalog_alias(scope).unwrap() else {
        panic!("catalog capture must be admitted");
    };
    assert_eq!(alias.transaction_id(), tx.id());
    alias
}
fn publish(cluster: &Cluster, scope: SqlScope, key: &[u8], value: &[u8]) {
    let mut tx = cluster.backend.begin_sql_scoped(scope.clone()).unwrap();
    tx.put(scope.table(), key, value).unwrap();
    tx.commit().unwrap();
}
fn all(tx: &mut dyn Session, alias: &CatalogAlias, reverse: bool) -> Vec<(Vec<u8>, Vec<u8>)> {
    let mut lower = Bound::Included(alias.scope().prefix().to_vec());
    let mut end = alias.scope().prefix().to_vec();
    *end.last_mut().unwrap() += 1;
    let mut upper = Bound::Excluded(end);
    let mut result = Vec::new();
    loop {
        let rows = tx
            .scan_alias_page(alias, lower.clone(), upper.clone(), reverse)
            .unwrap();
        if rows.is_empty() {
            return result;
        }
        assert!(rows.len() <= 64);
        let last = rows.last().unwrap().key.clone();
        if reverse {
            upper = Bound::Excluded(last);
        } else {
            lower = Bound::Excluded(last);
        }
        result.extend(rows.into_iter().map(|row| (row.key, row.value)));
    }
}

#[test]
fn stale_alias_refusal_keeps_original_attempt_and_fresh_alias_can_commit() {
    let cluster = Cluster::new_sql_tables();
    publish(&cluster, main(), b"a/row", b"old");
    let mut tx = cluster.backend.begin_sql_scoped(main()).unwrap();
    let id = tx.id();
    let old = capture(tx.as_mut(), main());
    publish(&cluster, main(), b"a/row", b"fresh");
    let fresh = capture(tx.as_mut(), main());
    assert_ne!(old, fresh);
    assert_eq!(
        tx.admit_alias_write(&old, WriteMode::Reserved).unwrap(),
        WriteAdmission::SnapshotChanged
    );
    assert_eq!(tx.id(), id);
    assert_eq!(tx.get_alias(&old, b"a/row").unwrap().unwrap(), b"old");
    tx.put_alias(&fresh, b"a/row", b"committed").unwrap();
    assert_eq!(
        tx.get_alias(&fresh, b"a/row").unwrap().unwrap(),
        b"committed"
    );
    assert_eq!(tx.get_alias(&old, b"a/row").unwrap().unwrap(), b"old");
    tx.commit().unwrap();
    let mut check = cluster.backend.begin_sql_scoped(main()).unwrap();
    assert_eq!(check.get(1, b"a/row").unwrap().unwrap(), b"committed");
    check.rollback().unwrap();
}

#[test]
fn late_auxiliary_capture_preserves_main_writes_and_commits_both_owners_on_reopen() {
    let cluster = Cluster::new_sql_tables();
    publish(&cluster, aux(), b"z/row", b"old");
    let mut tx = cluster.backend.begin_sql_scoped(main()).unwrap();
    let id = tx.id();
    let first = capture(tx.as_mut(), main());
    tx.put_alias(&first, b"a/row", b"private-main").unwrap();
    publish(&cluster, aux(), b"z/row", b"later");
    assert_eq!(
        tx.extend_catalog_scopes(scopes()).unwrap(),
        CatalogAdmission::Admitted
    );
    let second = capture(tx.as_mut(), aux());
    assert_eq!(tx.id(), id);
    assert_eq!(tx.get_alias(&second, b"z/row").unwrap().unwrap(), b"later");
    tx.put_alias(&second, b"z/row", b"private-aux").unwrap();
    assert_eq!(
        tx.get_alias(&first, b"a/row").unwrap().unwrap(),
        b"private-main"
    );
    tx.commit().unwrap();
    let cluster = cluster.reopen();
    let mut check = cluster.backend.begin_sql_scopes(scopes()).unwrap();
    assert_eq!(check.get(1, b"a/row").unwrap().unwrap(), b"private-main");
    assert_eq!(check.get(2, b"z/row").unwrap().unwrap(), b"private-aux");
    check.rollback().unwrap();
}

#[test]
fn duplicate_alias_pages_keep_independent_private_rows_tombstones_and_order() {
    let cluster = Cluster::new_sql_tables();
    let expected: Vec<_> = (0..140)
        .map(|i| (format!("a/{i:03}").into_bytes(), vec![i as u8]))
        .collect();
    let mut seed = cluster.backend.begin_sql_scoped(main()).unwrap();
    for (key, value) in &expected {
        seed.put(1, key, value).unwrap();
    }
    seed.commit().unwrap();
    let mut tx = cluster.backend.begin_sql_scoped(main()).unwrap();
    let writer = capture(tx.as_mut(), main());
    let sibling = capture(tx.as_mut(), main());
    assert_eq!(all(tx.as_mut(), &writer, false), expected);
    tx.put_alias(&writer, b"a/005", b"changed").unwrap();
    tx.delete_alias(&writer, b"a/006").unwrap();
    tx.delete_alias(&writer, b"a/missing").unwrap();
    tx.put_alias(&writer, b"a/900", b"added").unwrap();
    assert_eq!(
        tx.admit_alias_write(&sibling, WriteMode::Shared).unwrap(),
        WriteAdmission::WriterBusy
    );
    assert_eq!(all(tx.as_mut(), &sibling, false), expected);
    let mut changed = expected.clone();
    changed[5].1 = b"changed".to_vec();
    changed.remove(6);
    changed.push((b"a/900".to_vec(), b"added".to_vec()));
    assert_eq!(all(tx.as_mut(), &writer, false), changed);
    changed.reverse();
    assert_eq!(all(tx.as_mut(), &writer, true), changed);
    tx.commit().unwrap();
    let mut check = cluster.backend.begin_sql_scoped(main()).unwrap();
    assert_eq!(check.get(1, b"a/006").unwrap(), None);
    assert_eq!(check.get(1, b"a/900").unwrap().unwrap(), b"added");
    check.rollback().unwrap();
}

#[test]
fn alias_handles_and_bounds_cannot_expand_authority_or_poison_valid_operations() {
    let cluster = Cluster::new_sql_tables();
    let mut tx = cluster.backend.begin_sql_scopes(scopes()).unwrap();
    let alias = capture(tx.as_mut(), main());
    let mut other = cluster.backend.begin_sql_scoped(main()).unwrap();
    let foreign = capture(other.as_mut(), main());
    let forged = CatalogAlias::new(tx.id(), alias.serial(), aux()).unwrap();
    let unknown = CatalogAlias::new(tx.id(), u64::MAX, main()).unwrap();
    assert!(CatalogAlias::new(tx.id(), 0, main()).is_err());
    for bad in [&foreign, &forged, &unknown] {
        assert_eq!(
            tx.get_alias(bad, b"a/row").unwrap_err().kind(),
            ErrorKind::InvalidArgument
        );
        assert_eq!(
            tx.admit_alias_write(bad, WriteMode::Reserved)
                .unwrap_err()
                .kind(),
            ErrorKind::InvalidArgument
        );
    }
    assert_eq!(
        tx.get_alias(&alias, b"z/row").unwrap_err().kind(),
        ErrorKind::InvalidArgument
    );
    assert_eq!(
        tx.scan_alias_page(&alias, Bound::Unbounded, Bound::Unbounded, false)
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidArgument
    );
    assert_eq!(
        tx.put_alias(&alias, b"a/row", &vec![0; sto_core::limits::MAX_VALUE + 1])
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidArgument
    );
    assert_eq!(
        tx.capture_catalog_alias(SqlScope::new(1, b"a".to_vec()).unwrap())
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidArgument
    );
    tx.put_alias(&alias, b"a/row", b"valid").unwrap();
    assert_eq!(tx.get_alias(&alias, b"a/row").unwrap().unwrap(), b"valid");
    other.rollback().unwrap();
    tx.commit().unwrap();
}

#[test]
fn refused_alias_promotion_keeps_private_effects_and_retries_same_identity() {
    let cluster = Cluster::new_sql_tables();
    let mut blocker = cluster.backend.begin_sql_scoped(main()).unwrap();
    assert_eq!(
        blocker.admit_write_mode(WriteMode::Shared).unwrap(),
        WriteAdmission::Admitted
    );
    let mut tx = cluster.backend.begin_sql_scoped(main()).unwrap();
    let id = tx.id();
    let alias = capture(tx.as_mut(), main());
    tx.put_alias(&alias, b"a/row", b"kept").unwrap();
    assert_eq!(
        tx.admit_alias_write(&alias, WriteMode::Reserved).unwrap(),
        WriteAdmission::WriterBusy
    );
    assert_eq!(tx.get_alias(&alias, b"a/row").unwrap().unwrap(), b"kept");
    blocker.rollback().unwrap();
    assert_eq!(
        tx.admit_alias_write(&alias, WriteMode::Reserved).unwrap(),
        WriteAdmission::Admitted
    );
    assert_eq!(tx.id(), id);
    tx.commit().unwrap();
}

#[test]
fn alias_abort_and_drop_discard_private_effects_on_both_owners() {
    let cluster = Cluster::new_sql_tables();
    for explicit in [true, false] {
        let mut tx = cluster.backend.begin_sql_scopes(scopes()).unwrap();
        let first = capture(tx.as_mut(), main());
        let second = capture(tx.as_mut(), aux());
        tx.put_alias(&first, b"a/row", b"discard").unwrap();
        tx.put_alias(&second, b"z/row", b"discard").unwrap();
        if explicit {
            tx.rollback().unwrap();
        } else {
            drop(tx);
        }
        let mut check = cluster.backend.begin_sql_scopes(scopes()).unwrap();
        assert_eq!(check.get(1, b"a/row").unwrap(), None);
        assert_eq!(check.get(2, b"z/row").unwrap(), None);
        check.rollback().unwrap();
    }
}

#[cfg(feature = "test-hooks")]
#[test]
fn lost_alias_commit_reply_resolves_original_redo_without_replaying_later_rows() {
    let cluster = Cluster::new_sql_tables();
    let mut tx = cluster.backend.begin_sql_scopes(scopes()).unwrap();
    let id = tx.id();
    let first = capture(tx.as_mut(), main());
    let second = capture(tx.as_mut(), aux());
    tx.put_alias(&first, b"a/row", b"first-main").unwrap();
    tx.put_alias(&second, b"z/row", b"first-aux").unwrap();
    mako_kv::runtime::drop_next_commit_reply();
    let error = tx.commit().unwrap_err();
    assert_eq!(error.kind(), ErrorKind::UnknownCommit);
    assert_eq!(error.transaction_id(), Some(id));
    assert_eq!(cluster.backend.resolve(id).unwrap(), Outcome::Commit);
    publish(&cluster, main(), b"a/row", b"later-main");
    publish(&cluster, aux(), b"z/row", b"later-aux");
    assert_eq!(cluster.backend.resolve(id).unwrap(), Outcome::Commit);
    let cluster = cluster.reopen();
    let mut check = cluster.backend.begin_sql_scopes(scopes()).unwrap();
    assert_eq!(check.get(1, b"a/row").unwrap().unwrap(), b"later-main");
    assert_eq!(check.get(2, b"z/row").unwrap().unwrap(), b"later-aux");
    check.rollback().unwrap();
}

#[path = "catalog_alias_exclusion.rs"]
mod exclusion;
