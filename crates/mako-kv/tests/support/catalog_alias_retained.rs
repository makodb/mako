use super::*;
use mako_kv::staged::{Limits, PageLimits, StagedSession};
use std::sync::Arc;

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
fn direct_alias_exports_keep_each_base_and_activate_only_after_original_completion() {
    let cluster = Cluster::new_sql_tables();
    publish(&cluster, main(), b"a/row", b"20");
    let mut tx = cluster.backend.begin_sql_scopes(scopes()).unwrap();
    let old = capture(tx.as_mut(), main());
    let old_export = tx.export_catalog_alias(&old).unwrap();
    assert!(Arc::ptr_eq(
        &old_export,
        &tx.export_catalog_alias(&old).unwrap()
    ));
    assert!(old_export.check().is_err());
    publish(&cluster, main(), b"a/row", b"30");
    let fresh = capture(tx.as_mut(), main());
    tx.put_alias(&fresh, b"a/row", b"31").unwrap();
    // The immutable alias base was retained at capture, so direct export can
    // follow a native mutation without trying to export the modified frame.
    let fresh_export = tx.export_catalog_alias(&fresh).unwrap();
    assert!(!Arc::ptr_eq(&old_export, &fresh_export));
    assert!(fresh_export.check().is_err());
    tx.commit().unwrap();
    assert_eq!(old_export.outcome().unwrap(), Outcome::Commit);
    assert_eq!(fresh_export.outcome().unwrap(), Outcome::Commit);
    assert_eq!(old_export.get(1, b"a/row").unwrap().unwrap(), b"20");
    assert_eq!(fresh_export.get(1, b"a/row").unwrap().unwrap(), b"30");
    assert_eq!(
        fresh_export.get(2, b"z/row").unwrap_err().kind(),
        ErrorKind::InvalidArgument
    );
    assert_eq!(
        fresh_export.get(1, b"other/row").unwrap_err().kind(),
        ErrorKind::InvalidArgument
    );
    publish(&cluster, main(), b"a/row", b"40");
    assert_eq!(old_export.get(1, b"a/row").unwrap().unwrap(), b"20");
    assert_eq!(fresh_export.get(1, b"a/row").unwrap().unwrap(), b"30");
}

#[test]
fn staged_completion_keeps_old_alias_and_committed_writer_overlay_with_cursor_position() {
    let cluster = Cluster::new_sql_tables();
    publish(&cluster, main(), b"a/row", b"20");
    let mut tx = begin(&cluster);
    let old = captured(&mut tx, main());
    publish(&cluster, main(), b"a/row", b"30");
    let writer = captured(&mut tx, main());
    let second = captured(&mut tx, aux());
    tx.put_alias(&writer, b"a/row", b"31").unwrap();
    tx.put_alias(&writer, b"a/second", b"next").unwrap();
    tx.put_alias(&second, b"z/row", b"aux").unwrap();
    let mut cursor = tx
        .alias_cursor(
            &writer,
            Bound::Included(b"a/".to_vec()),
            Bound::Excluded(b"a0".to_vec()),
            false,
        )
        .unwrap();
    let page = tx
        .page(
            &mut cursor,
            PageLimits {
                rows: 1,
                bytes: 1024,
            },
        )
        .unwrap();
    assert_eq!(page.rows[0].value, b"31");
    assert!(!page.done);
    let completed = tx.commit_retaining();
    completed.result.unwrap();
    assert_eq!(completed.outcome, Some(Outcome::Commit));
    let mut reader = completed.reader.unwrap();
    publish(&cluster, main(), b"a/row", b"later");
    assert_eq!(reader.get_alias(&old, b"a/row").unwrap().unwrap(), b"20");
    assert_eq!(reader.get_alias(&writer, b"a/row").unwrap().unwrap(), b"31");
    assert_eq!(
        reader.get_alias(&second, b"z/row").unwrap().unwrap(),
        b"aux"
    );
    let page = reader.page(&mut cursor, PageLimits::default()).unwrap();
    assert_eq!(page.rows.len(), 1);
    assert_eq!(page.rows[0].key, b"a/second");
    assert!(page.done);
    let reverse = reader
        .scan_alias(
            &writer,
            Bound::Included(b"a/".to_vec()),
            Bound::Excluded(b"a0".to_vec()),
            true,
            10,
        )
        .unwrap();
    assert_eq!(
        reverse
            .iter()
            .map(|row| row.value.as_slice())
            .collect::<Vec<_>>(),
        [b"next".as_slice(), b"31"]
    );
}

#[test]
fn retained_alias_abort_discards_every_overlay_but_keeps_independent_bases() {
    let cluster = Cluster::new_sql_tables();
    publish(&cluster, main(), b"a/row", b"base");
    let mut tx = begin(&cluster);
    let first = captured(&mut tx, main());
    let second = captured(&mut tx, aux());
    tx.delete_alias(&first, b"a/row").unwrap();
    tx.put_alias(&second, b"z/new", b"discard").unwrap();
    let completed = tx.rollback_retaining();
    completed.result.unwrap();
    assert_eq!(completed.outcome, Some(Outcome::Abort));
    let mut reader = completed.reader.unwrap();
    publish(&cluster, main(), b"a/row", b"later");
    assert_eq!(
        reader.get_alias(&first, b"a/row").unwrap().unwrap(),
        b"base"
    );
    assert_eq!(reader.get_alias(&second, b"z/new").unwrap(), None);
}

#[test]
fn failed_alias_flush_retains_confirmed_abort_bases_without_private_effects() {
    let cluster = Cluster::new_sql_tables();
    publish(&cluster, main(), b"a/row", b"base");
    let mut tx = begin(&cluster);
    let first = captured(&mut tx, main());
    let second = captured(&mut tx, aux());
    tx.put_alias(&first, b"a/row", b"conflicts").unwrap();
    tx.put_alias(&second, b"z/row", b"must-abort").unwrap();
    publish(&cluster, main(), b"a/row", b"foreign");
    let completed = tx.commit_retaining();
    assert_eq!(completed.result.unwrap_err().kind(), ErrorKind::Busy);
    assert_eq!(completed.outcome, Some(Outcome::Abort));
    let mut reader = completed.reader.unwrap();
    assert_eq!(
        reader.get_alias(&first, b"a/row").unwrap().unwrap(),
        b"base"
    );
    assert_eq!(reader.get_alias(&second, b"z/row").unwrap(), None);
}

#[cfg(feature = "test-hooks")]
#[test]
fn lost_terminal_reply_permanently_fences_every_alias_export_after_resolution() {
    let cluster = Cluster::new_sql_tables();
    let mut tx = cluster.backend.begin_sql_scopes(scopes()).unwrap();
    let id = tx.id();
    let first = capture(tx.as_mut(), main());
    let second = capture(tx.as_mut(), aux());
    let views = [
        tx.export_catalog_alias(&first).unwrap(),
        tx.export_catalog_alias(&second).unwrap(),
    ];
    tx.put_alias(&first, b"a/row", b"committed").unwrap();
    tx.put_alias(&second, b"z/row", b"committed").unwrap();
    mako_kv::runtime::drop_next_commit_reply();
    assert_eq!(tx.commit().unwrap_err().kind(), ErrorKind::UnknownCommit);
    assert!(views.iter().all(|view| view.check().is_err()));
    assert_eq!(cluster.backend.resolve(id).unwrap(), Outcome::Commit);
    assert!(views.iter().all(|view| view.check().is_err()));
}

#[test]
fn abandoned_alias_export_never_activates_after_source_drop() {
    let cluster = Cluster::new_sql_tables();
    let mut tx = cluster.backend.begin_sql_scoped(main()).unwrap();
    let alias = capture(tx.as_mut(), main());
    let view = tx.export_catalog_alias(&alias).unwrap();
    drop(tx);
    assert!(view.check().is_err());
    let mut next = cluster.backend.begin_sql_scoped(main()).unwrap();
    let alias = capture(next.as_mut(), main());
    next.put_alias(&alias, b"a/row", b"next").unwrap();
    next.commit().unwrap();
    assert!(view.check().is_err());
}

#[test]
fn retained_alias_owns_runtime_after_the_backend_handle_drops() {
    let cluster = Cluster::new_sql_tables();
    publish(&cluster, main(), b"a/row", b"base");
    let mut tx = cluster.backend.begin_sql_scoped(main()).unwrap();
    let alias = capture(tx.as_mut(), main());
    let view = tx.export_catalog_alias(&alias).unwrap();
    tx.rollback().unwrap();
    let cluster_guard = cluster.release_backend();
    assert_eq!(view.get(1, b"a/row").unwrap().unwrap(), b"base");
    drop(view);
    drop(cluster_guard);
}
