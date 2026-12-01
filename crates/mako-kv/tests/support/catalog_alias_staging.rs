use super::*;
use mako_kv::staged::{Limits, PageLimits, StagedSession};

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
fn rollback_to_retains_a_late_alias_snapshot_while_a_fresh_alias_commits() {
    let cluster = Cluster::new_sql_tables();
    publish(&cluster, aux(), b"z/row", b"20");
    let mut tx = begin(&cluster);
    let first = captured(&mut tx, main());
    tx.put_alias(&first, b"a/row", b"keep").unwrap();
    let mark = tx.savepoint().unwrap();
    let old = captured(&mut tx, aux());
    assert_eq!(tx.get_alias(&old, b"z/row").unwrap().unwrap(), b"20");
    publish(&cluster, aux(), b"z/row", b"30");
    tx.put_alias(&first, b"a/row", b"discard").unwrap();
    tx.rollback_to(mark).unwrap();
    assert_eq!(tx.get_alias(&old, b"z/row").unwrap().unwrap(), b"20");
    let fresh = captured(&mut tx, aux());
    assert_eq!(tx.get_alias(&fresh, b"z/row").unwrap().unwrap(), b"30");
    tx.put_alias(&fresh, b"z/row", b"31").unwrap();
    assert_eq!(tx.get_alias(&old, b"z/row").unwrap().unwrap(), b"20");
    assert_eq!(tx.get_alias(&first, b"a/row").unwrap().unwrap(), b"keep");
    tx.commit().unwrap();
    let mut check = cluster.backend.begin_sql_scopes(scopes()).unwrap();
    assert_eq!(check.get(1, b"a/row").unwrap().unwrap(), b"keep");
    assert_eq!(check.get(2, b"z/row").unwrap().unwrap(), b"31");
    check.rollback().unwrap();
}

#[test]
fn one_savepoint_stack_restores_alias_overlays_and_invalidates_old_cursors() {
    let cluster = Cluster::new_sql_tables();
    let mut tx = begin(&cluster);
    let first = captured(&mut tx, main());
    let second = captured(&mut tx, aux());
    let sibling = captured(&mut tx, main());
    tx.put_alias(&first, b"a/row", b"outer-a").unwrap();
    tx.put_alias(&second, b"z/row", b"outer-z").unwrap();
    let outer = tx.savepoint().unwrap();
    tx.put_alias(&first, b"a/row", b"inner-a").unwrap();
    tx.delete_alias(&second, b"z/row").unwrap();
    let inner = tx.savepoint().unwrap();
    tx.put_alias(&second, b"z/new", b"new").unwrap();
    let mut cursor = tx
        .alias_cursor(
            &first,
            Bound::Included(b"a/".to_vec()),
            Bound::Excluded(b"a0".to_vec()),
            false,
        )
        .unwrap();
    tx.rollback_to(inner).unwrap();
    assert_eq!(
        tx.page(&mut cursor, PageLimits::default())
            .err()
            .unwrap()
            .kind(),
        ErrorKind::InvalidArgument
    );
    assert_eq!(tx.get_alias(&second, b"z/new").unwrap(), None);
    assert_eq!(tx.get_alias(&first, b"a/row").unwrap().unwrap(), b"inner-a");
    tx.release(inner).unwrap();
    tx.rollback_to(outer).unwrap();
    assert_eq!(tx.get_alias(&first, b"a/row").unwrap().unwrap(), b"outer-a");
    assert_eq!(
        tx.get_alias(&second, b"z/row").unwrap().unwrap(),
        b"outer-z"
    );
    assert_eq!(tx.get_alias(&sibling, b"a/row").unwrap(), None);
    assert_eq!(
        tx.admit_alias_write(&sibling, WriteMode::Shared)
            .unwrap_err()
            .kind(),
        ErrorKind::TryAgain
    );
    tx.commit().unwrap();
}

#[test]
fn stale_staged_alias_refusal_preserves_other_catalog_writes_and_marks() {
    let cluster = Cluster::new_sql_tables();
    publish(&cluster, aux(), b"z/row", b"old");
    let mut tx = begin(&cluster);
    let id = tx.id();
    let first = captured(&mut tx, main());
    let old = captured(&mut tx, aux());
    tx.put_alias(&first, b"a/row", b"keep").unwrap();
    let mark = tx.savepoint().unwrap();
    publish(&cluster, aux(), b"z/row", b"fresh");
    assert_eq!(
        tx.put_alias(&old, b"z/row", b"refused").unwrap_err().kind(),
        ErrorKind::Busy
    );
    assert_eq!(tx.id(), id);
    assert_eq!(tx.get_alias(&first, b"a/row").unwrap().unwrap(), b"keep");
    assert_eq!(tx.get_alias(&old, b"z/row").unwrap().unwrap(), b"old");
    tx.rollback_to(mark).unwrap();
    let fresh = captured(&mut tx, aux());
    tx.put_alias(&fresh, b"z/row", b"committed").unwrap();
    tx.commit().unwrap();
}

#[test]
fn alias_state_budgets_are_shared_and_page_budget_refusal_keeps_cursor_position() {
    let cluster = Cluster::new_sql_tables();
    let mut tx = StagedSession::begin_sql_scopes(
        &cluster.backend,
        scopes(),
        Limits {
            keys: 2,
            ..Limits::default()
        },
    )
    .unwrap();
    let first = captured(&mut tx, main());
    let second = captured(&mut tx, aux());
    tx.put_alias(&first, b"a/row", b"long-value").unwrap();
    let mark = tx.savepoint().unwrap();
    tx.put_alias(&second, b"z/row", b"second").unwrap();
    assert_eq!(
        tx.put_alias(&first, b"a/third", b"refused")
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidArgument
    );
    tx.rollback_to(mark).unwrap();
    tx.put_alias(&first, b"a/third", b"allowed").unwrap();
    let mut cursor = tx
        .alias_cursor(
            &first,
            Bound::Included(b"a/".to_vec()),
            Bound::Excluded(b"a0".to_vec()),
            false,
        )
        .unwrap();
    assert_eq!(
        tx.page(&mut cursor, PageLimits { rows: 1, bytes: 1 })
            .err()
            .unwrap()
            .kind(),
        ErrorKind::Incomplete
    );
    let first_page = tx
        .page(
            &mut cursor,
            PageLimits {
                rows: 1,
                bytes: 1024,
            },
        )
        .unwrap();
    assert_eq!(first_page.rows[0].key, b"a/row");
    assert!(!first_page.done);
    let last = tx.page(&mut cursor, PageLimits::default()).unwrap();
    assert_eq!(last.rows[0].key, b"a/third");
    assert!(last.done);
    assert_eq!(tx.get_alias(&second, b"z/row").unwrap(), None);
    tx.commit().unwrap();
}

#[test]
fn staged_alias_effects_stay_private_until_commit_and_rollback_restores_native_base() {
    let cluster = Cluster::new_sql_tables();
    publish(&cluster, main(), b"a/row", b"base");
    let mut tx = begin(&cluster);
    let alias = captured(&mut tx, main());
    let sibling = captured(&mut tx, main());
    let mark = tx.savepoint().unwrap();
    tx.put_alias(&alias, b"a/row", b"private").unwrap();
    tx.put_alias(&alias, b"a/new", b"private-new").unwrap();
    assert_eq!(tx.get_alias(&sibling, b"a/row").unwrap().unwrap(), b"base");
    let mut foreign = cluster.backend.begin_sql_scoped(main()).unwrap();
    assert_eq!(foreign.get(1, b"a/row").unwrap().unwrap(), b"base");
    assert_eq!(foreign.get(1, b"a/new").unwrap(), None);
    foreign.rollback().unwrap();
    tx.rollback_to(mark).unwrap();
    assert_eq!(tx.get_alias(&alias, b"a/row").unwrap().unwrap(), b"base");
    assert_eq!(tx.get_alias(&alias, b"a/new").unwrap(), None);
    tx.commit().unwrap();
}

#[cfg(feature = "test-hooks")]
#[test]
fn staged_alias_commit_keeps_its_original_identity_after_a_lost_reply() {
    let cluster = Cluster::new_sql_tables();
    let mut tx = begin(&cluster);
    let id = tx.id();
    let first = captured(&mut tx, main());
    let second = captured(&mut tx, aux());
    tx.put_alias(&first, b"a/row", b"once-a").unwrap();
    let mark = tx.savepoint().unwrap();
    tx.put_alias(&second, b"z/discard", b"discard").unwrap();
    tx.rollback_to(mark).unwrap();
    tx.put_alias(&second, b"z/row", b"once-z").unwrap();
    mako_kv::runtime::drop_next_commit_reply();
    let error = tx.commit().unwrap_err();
    assert_eq!(error.kind(), ErrorKind::UnknownCommit);
    assert_eq!(error.transaction_id(), Some(id));
    assert_eq!(cluster.backend.resolve(id).unwrap(), Outcome::Commit);
    publish(&cluster, main(), b"a/row", b"later");
    assert_eq!(cluster.backend.resolve(id).unwrap(), Outcome::Commit);
    let mut check = cluster.backend.begin_sql_scopes(scopes()).unwrap();
    assert_eq!(check.get(1, b"a/row").unwrap().unwrap(), b"later");
    assert_eq!(check.get(2, b"z/row").unwrap().unwrap(), b"once-z");
    assert_eq!(check.get(2, b"z/discard").unwrap(), None);
    check.rollback().unwrap();
}
