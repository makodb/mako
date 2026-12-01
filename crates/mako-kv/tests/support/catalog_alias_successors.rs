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
        panic!("alias")
    };
    alias
}

#[test]
fn retained_read_only_attempt_attaches_a_fresh_catalog_without_refreshing_old_aliases() {
    let cluster = Cluster::new_sql_tables();
    let mut tx =
        StagedSession::begin_sql_scoped(&cluster.backend, main(), Limits::default()).unwrap();
    let first = captured(&mut tx, main());
    tx.put_alias(&first, b"a/row", b"20").unwrap();
    let done = tx.commit_retaining();
    done.result.unwrap();
    let mut reader = done.reader.unwrap();
    publish(&cluster, main(), b"a/row", b"30");
    publish(&cluster, aux(), b"z/row", b"40");
    let mut next = reader.begin_alias_reader().unwrap();
    let old = next.successor_alias(&first).unwrap();
    assert_eq!(next.catalog_scopes().unwrap().as_slice(), [main()]);
    assert_eq!(next.get_alias(&old, b"a/row").unwrap().unwrap(), b"20");
    assert_eq!(
        next.extend_catalog_scopes(scopes()).unwrap(),
        mako_kv::CatalogAdmission::Admitted
    );
    let fresh = captured(&mut next, aux());
    assert_eq!(next.get_alias(&fresh, b"z/row").unwrap().unwrap(), b"40");
    next.put_alias(&fresh, b"z/row", b"41").unwrap();
    assert_eq!(
        next.put_alias(&old, b"a/row", b"refuse")
            .unwrap_err()
            .kind(),
        ErrorKind::Busy
    );
    let done = next.commit_retaining();
    done.result.unwrap();
    let mut retained = done.reader.unwrap();
    assert_eq!(retained.get_alias(&old, b"a/row").unwrap().unwrap(), b"20");
    assert_eq!(
        retained.get_alias(&fresh, b"z/row").unwrap().unwrap(),
        b"41"
    );
    assert_eq!(reader.get_alias(&first, b"a/row").unwrap().unwrap(), b"20");
    let mut check = cluster.backend.begin_sql_scopes(scopes()).unwrap();
    assert_eq!(check.get(1, b"a/row").unwrap().unwrap(), b"30");
    assert_eq!(check.get(2, b"z/row").unwrap().unwrap(), b"41");
    check.rollback().unwrap();
}

#[test]
fn successor_keeps_stale_siblings_and_never_replays_their_committed_values() {
    let cluster = Cluster::new_sql_tables();
    publish(&cluster, main(), b"a/row", b"20");
    publish(&cluster, aux(), b"z/row", b"20");
    let mut tx = begin(&cluster);
    let old = captured(&mut tx, main());
    publish(&cluster, main(), b"a/row", b"30");
    let writer = captured(&mut tx, main());
    let other = captured(&mut tx, aux());
    tx.put_alias(&writer, b"a/row", b"31").unwrap();
    tx.put_alias(&other, b"z/row", b"21").unwrap();
    let done = tx.commit_retaining();
    done.result.unwrap();
    let mut reader = done.reader.unwrap();
    publish(&cluster, aux(), b"z/row", b"foreign");
    let mut next = reader
        .begin_alias_successor(&writer, WriteMode::Shared)
        .unwrap();
    let old_next = next.successor_alias(&old).unwrap();
    let writer_next = next.successor_alias(&writer).unwrap();
    let other_next = next.successor_alias(&other).unwrap();
    assert_ne!(writer_next.transaction_id(), writer.transaction_id());
    assert_eq!(next.get_alias(&old_next, b"a/row").unwrap().unwrap(), b"20");
    assert_eq!(
        next.get_alias(&writer_next, b"a/row").unwrap().unwrap(),
        b"31"
    );
    assert_eq!(
        next.get_alias(&other_next, b"z/row").unwrap().unwrap(),
        b"21"
    );
    next.put_alias(&writer_next, b"a/row", b"32").unwrap();
    assert_eq!(
        next.put_alias(&other_next, b"z/row", b"must-refuse")
            .unwrap_err()
            .kind(),
        ErrorKind::Busy
    );
    assert_eq!(
        next.get_alias(&writer_next, b"a/row").unwrap().unwrap(),
        b"32"
    );
    let done = next.commit_retaining();
    done.result.unwrap();
    let mut second = done.reader.unwrap();
    assert_eq!(
        second.get_alias(&old_next, b"a/row").unwrap().unwrap(),
        b"20"
    );
    assert_eq!(
        second.get_alias(&other_next, b"z/row").unwrap().unwrap(),
        b"21"
    );
    let mut third = second
        .begin_alias_successor(&writer_next, WriteMode::Shared)
        .unwrap();
    let third_writer = third.successor_alias(&writer_next).unwrap();
    let third_other = third.successor_alias(&other_next).unwrap();
    assert_eq!(
        third.get_alias(&third_other, b"z/row").unwrap().unwrap(),
        b"21"
    );
    third.put_alias(&third_writer, b"a/row", b"33").unwrap();
    third.commit().unwrap();
    assert_eq!(reader.get_alias(&writer, b"a/row").unwrap().unwrap(), b"31");
    let mut check = cluster.backend.begin_sql_scopes(scopes()).unwrap();
    assert_eq!(check.get(1, b"a/row").unwrap().unwrap(), b"33");
    assert_eq!(check.get(2, b"z/row").unwrap().unwrap(), b"foreign");
    check.rollback().unwrap();
}

#[test]
fn successor_abort_keeps_prior_commits_and_binds_new_outcome_without_relabeling_sources() {
    let cluster = Cluster::new_sql_tables();
    let mut tx = begin(&cluster);
    let first = captured(&mut tx, main());
    let other = captured(&mut tx, aux());
    tx.put_alias(&first, b"a/row", b"committed").unwrap();
    tx.put_alias(&other, b"z/row", b"prior").unwrap();
    let done = tx.commit_retaining();
    done.result.unwrap();
    let mut reader = done.reader.unwrap();
    let mut next = reader
        .begin_alias_successor(&first, WriteMode::Shared)
        .unwrap();
    let first_next = next.successor_alias(&first).unwrap();
    let other_next = next.successor_alias(&other).unwrap();
    next.put_alias(&first_next, b"a/row", b"discard").unwrap();
    let done = next.rollback_retaining();
    done.result.unwrap();
    assert_eq!(done.outcome, Some(Outcome::Abort));
    let mut aborted = done.reader.unwrap();
    assert_eq!(
        aborted.get_alias(&first_next, b"a/row").unwrap().unwrap(),
        b"committed"
    );
    assert_eq!(
        aborted.get_alias(&other_next, b"z/row").unwrap().unwrap(),
        b"prior"
    );
    let mut third = aborted
        .begin_alias_successor(&first_next, WriteMode::Shared)
        .unwrap();
    let selected = third.successor_alias(&first_next).unwrap();
    third.put_alias(&selected, b"a/row", b"next").unwrap();
    third.commit().unwrap();
    assert_eq!(
        reader.get_alias(&first, b"a/row").unwrap().unwrap(),
        b"committed"
    );
}

#[test]
fn stale_selected_alias_refuses_without_replacing_its_retained_reader() {
    let cluster = Cluster::new_sql_tables();
    let mut tx = begin(&cluster);
    let first = captured(&mut tx, main());
    tx.put_alias(&first, b"a/row", b"own").unwrap();
    let done = tx.commit_retaining();
    done.result.unwrap();
    let mut reader = done.reader.unwrap();
    publish(&cluster, main(), b"a/row", b"foreign");
    for _ in 0..3 {
        assert_eq!(
            reader
                .begin_alias_successor(&first, WriteMode::Shared)
                .err()
                .unwrap()
                .kind(),
            ErrorKind::Busy
        );
        assert_eq!(reader.get_alias(&first, b"a/row").unwrap().unwrap(), b"own");
    }
    let mut check = cluster.backend.begin_sql_scoped(main()).unwrap();
    assert_eq!(check.get(1, b"a/row").unwrap().unwrap(), b"foreign");
    check.rollback().unwrap();
}

#[test]
fn successor_exempts_its_own_retained_alias_without_a_redundant_capture_reader() {
    let cluster = Cluster::new_sql_tables();
    let mut tx = begin(&cluster);
    let first = captured(&mut tx, main());
    let other = captured(&mut tx, aux());
    tx.put_alias(&first, b"a/row", b"own").unwrap();
    tx.put_alias(&other, b"z/row", b"other").unwrap();
    let done = tx.commit_retaining();
    done.result.unwrap();
    let mut reader = done.reader.unwrap();
    let mut next = reader
        .begin_alias_successor(&first, WriteMode::Reserved)
        .unwrap();
    let first_next = next.successor_alias(&first).unwrap();
    let other_next = next.successor_alias(&other).unwrap();
    assert_eq!(
        next.exclude_alias_readers(&first_next).unwrap(),
        ReaderExclusion::Granted
    );
    next.put_alias(&other_next, b"z/row", b"new-other").unwrap();
    assert_eq!(
        next.exclude_alias_readers(&other_next).unwrap(),
        ReaderExclusion::Granted
    );
    next.put_alias(&first_next, b"a/row", b"new-own").unwrap();
    next.commit().unwrap();
    assert_eq!(reader.get_alias(&first, b"a/row").unwrap().unwrap(), b"own");
}

#[test]
fn inherited_tombstones_and_ordered_scans_survive_savepoints_and_completion() {
    let cluster = Cluster::new_sql_tables();
    publish(&cluster, aux(), b"z/a", b"base-a");
    publish(&cluster, aux(), b"z/c", b"base-c");
    let mut tx = begin(&cluster);
    let first = captured(&mut tx, main());
    let other = captured(&mut tx, aux());
    tx.put_alias(&first, b"a/row", b"first").unwrap();
    tx.delete_alias(&other, b"z/a").unwrap();
    tx.put_alias(&other, b"z/b", b"committed-b").unwrap();
    let done = tx.commit_retaining();
    done.result.unwrap();
    let mut reader = done.reader.unwrap();
    publish(&cluster, aux(), b"z/a", b"foreign-a");
    let mut next = reader
        .begin_alias_successor(&first, WriteMode::Shared)
        .unwrap();
    let first_next = next.successor_alias(&first).unwrap();
    let other_next = next.successor_alias(&other).unwrap();
    let mark = next.savepoint().unwrap();
    next.put_alias(&first_next, b"a/row", b"undo").unwrap();
    next.rollback_to(mark).unwrap();
    for reverse in [false, true] {
        let rows = next
            .scan_alias(
                &other_next,
                Bound::Included(b"z/".to_vec()),
                Bound::Excluded(b"z0".to_vec()),
                reverse,
                8,
            )
            .unwrap();
        let mut expected = vec![b"z/b".to_vec(), b"z/c".to_vec()];
        if reverse {
            expected.reverse();
        }
        assert_eq!(
            rows.iter().map(|row| row.key.clone()).collect::<Vec<_>>(),
            expected
        );
    }
    next.commit().unwrap();
    let mut check = cluster.backend.begin_sql_scoped(aux()).unwrap();
    assert_eq!(check.get(2, b"z/a").unwrap().unwrap(), b"foreign-a");
    check.rollback().unwrap();
}

fn source(cluster: &Cluster) -> std::sync::Arc<dyn mako_kv::ReadView> {
    let mut seed = cluster.backend.begin_sql_scoped(main()).unwrap();
    let alias = capture(seed.as_mut(), main());
    let view = seed.export_catalog_alias(&alias).unwrap();
    seed.rollback().unwrap();
    view
}

#[test]
fn rejected_inheritance_preserves_sibling_writes_and_the_exact_old_source() {
    let cluster = Cluster::new_sql_tables();
    let foreign = Cluster::new_sql_tables();
    publish(&cluster, main(), b"a/row", b"old");
    let own = source(&cluster);
    let wrong_runtime = source(&foreign);
    let mut seed = cluster.backend.begin_sql_scopes(scopes()).unwrap();
    let other = capture(seed.as_mut(), aux());
    let wrong_scope = seed.export_catalog_alias(&other).unwrap();
    let not_alias = seed.export_read_view().unwrap();
    seed.rollback().unwrap();
    let mut pending_tx = cluster.backend.begin_sql_scoped(main()).unwrap();
    let pending_alias = capture(pending_tx.as_mut(), main());
    let pending = pending_tx.export_catalog_alias(&pending_alias).unwrap();
    publish(&cluster, main(), b"a/row", b"new");
    let mut tx = cluster.backend.begin_sql_scopes(scopes()).unwrap();
    let sibling = capture(tx.as_mut(), aux());
    tx.put_alias(&sibling, b"z/row", b"keep").unwrap();
    for source in [wrong_runtime, wrong_scope, not_alias] {
        assert_eq!(
            tx.inherit_catalog_alias(main(), source).unwrap_err().kind(),
            ErrorKind::InvalidArgument
        );
    }
    assert_eq!(
        tx.inherit_catalog_alias(main(), pending)
            .unwrap_err()
            .kind(),
        ErrorKind::Busy
    );
    let AliasCapture::Ready(inherited) = tx.inherit_catalog_alias(main(), own.clone()).unwrap()
    else {
        panic!("inherited alias")
    };
    assert_eq!(tx.get_alias(&inherited, b"a/row").unwrap().unwrap(), b"old");
    assert_eq!(
        tx.admit_alias_write(&inherited, WriteMode::Shared).unwrap(),
        WriteAdmission::SnapshotChanged
    );
    assert_eq!(tx.get_alias(&sibling, b"z/row").unwrap().unwrap(), b"keep");
    tx.commit().unwrap();
    pending_tx.rollback().unwrap();
    assert_eq!(own.get(1, b"a/row").unwrap().unwrap(), b"old");
    let mut check = cluster.backend.begin_sql_scopes(scopes()).unwrap();
    assert_eq!(check.get(1, b"a/row").unwrap().unwrap(), b"new");
    assert_eq!(check.get(2, b"z/row").unwrap().unwrap(), b"keep");
    check.rollback().unwrap();
}
fn inherit(
    tx: &mut dyn Session,
    scope: SqlScope,
    view: std::sync::Arc<dyn mako_kv::ReadView>,
) -> CatalogAlias {
    let AliasCapture::Ready(alias) = tx.inherit_catalog_alias(scope, view).unwrap() else {
        panic!("inherited alias")
    };
    alias
}

#[test]
fn inherited_exports_wait_for_this_completion_and_preserve_the_sources_own_outcome() {
    let cluster = Cluster::new_sql_tables();
    publish(&cluster, main(), b"a/row", b"20");
    let source = source(&cluster);
    assert_eq!(source.outcome().unwrap(), Outcome::Abort);
    for commit in [false, true] {
        let mut tx = source.begin_alias_session().unwrap();
        let alias = inherit(tx.as_mut(), main(), source.clone());
        let exported = tx.export_catalog_alias(&alias).unwrap();
        assert_eq!(exported.check().unwrap_err().kind(), ErrorKind::Busy);
        assert_eq!(
            exported.get(1, b"a/row").unwrap_err().kind(),
            ErrorKind::Busy
        );
        if commit {
            tx.commit().unwrap();
        } else {
            tx.rollback().unwrap();
        }
        assert_eq!(
            exported.outcome().unwrap(),
            if commit {
                Outcome::Commit
            } else {
                Outcome::Abort
            }
        );
        assert_eq!(exported.get(1, b"a/row").unwrap().unwrap(), b"20");
        assert_eq!(source.outcome().unwrap(), Outcome::Abort);
    }
}

#[test]
fn abandoned_inherited_export_fails_without_invalidating_its_completed_source() {
    let cluster = Cluster::new_sql_tables();
    let source = source(&cluster);
    let mut tx = source.begin_alias_session().unwrap();
    let alias = inherit(tx.as_mut(), main(), source.clone());
    let exported = tx.export_catalog_alias(&alias).unwrap();
    drop(tx);
    assert!(exported.check().is_err());
    source.check().unwrap();
    source.begin_alias_session().unwrap().rollback().unwrap();
    assert!(exported.check().is_err());
}

#[cfg(feature = "test-hooks")]
#[test]
fn lost_inherited_completion_fences_only_new_handles_and_never_replays_old_values() {
    let cluster = Cluster::new_sql_tables();
    publish(&cluster, main(), b"a/row", b"old");
    let source = source(&cluster);
    let mut tx = cluster.backend.begin_sql_scopes(scopes()).unwrap();
    let inherited = inherit(tx.as_mut(), main(), source.clone());
    let writer = capture(tx.as_mut(), aux());
    let exported = tx.export_catalog_alias(&inherited).unwrap();
    tx.put_alias(&writer, b"z/row", b"saved").unwrap();
    let id = tx.id();
    mako_kv::runtime::drop_next_commit_reply();
    assert_eq!(tx.commit().unwrap_err().kind(), ErrorKind::UnknownCommit);
    assert!(exported.check().is_err());
    source.check().unwrap();
    assert_eq!(cluster.backend.resolve(id).unwrap(), Outcome::Commit);
    assert!(exported.check().is_err());
    publish(&cluster, main(), b"a/row", b"foreign");
    assert_eq!(cluster.backend.resolve(id).unwrap(), Outcome::Commit);
    assert_eq!(source.get(1, b"a/row").unwrap().unwrap(), b"old");
    let mut check = cluster.backend.begin_sql_scopes(scopes()).unwrap();
    assert_eq!(check.get(1, b"a/row").unwrap().unwrap(), b"foreign");
    assert_eq!(check.get(2, b"z/row").unwrap().unwrap(), b"saved");
    check.rollback().unwrap();
}

#[cfg(feature = "test-hooks")]
#[test]
fn publication_after_source_check_refuses_only_that_alias_and_preserves_other_private_writes() {
    use mako_kv::runtime::successor_pause::{self, Point};
    let cluster = Cluster::new_sql_tables();
    let mut tx = begin(&cluster);
    let first = captured(&mut tx, main());
    let other = captured(&mut tx, aux());
    tx.put_alias(&first, b"a/row", b"old").unwrap();
    tx.put_alias(&other, b"z/row", b"old-aux").unwrap();
    let done = tx.commit_retaining();
    done.result.unwrap();
    let mut reader = done.reader.unwrap();
    let mut candidate = reader
        .begin_alias_successor(&other, WriteMode::Shared)
        .unwrap();
    let candidate_id = candidate.id();
    let first_next = candidate.successor_alias(&first).unwrap();
    let other_next = candidate.successor_alias(&other).unwrap();
    candidate
        .put_alias(&other_next, b"z/row", b"private-aux")
        .unwrap();
    let pause = successor_pause::arm(reader.id(), Point::BeforeAliasAdmission).unwrap();
    let operation = std::thread::spawn(move || {
        let error = candidate
            .put_alias(&first_next, b"a/row", b"must-refuse")
            .unwrap_err();
        (candidate, other_next, error)
    });
    assert_eq!(pause.wait_reached(), candidate_id);
    publish(&cluster, main(), b"a/row", b"foreign");
    drop(pause);
    let (mut candidate, other_next, error) = operation.join().unwrap();
    assert_eq!(error.kind(), ErrorKind::Busy);
    assert_eq!(candidate.id(), candidate_id);
    assert_eq!(
        candidate.get_alias(&other_next, b"z/row").unwrap().unwrap(),
        b"private-aux"
    );
    candidate.commit().unwrap();
    let mut check = cluster.backend.begin_sql_scopes(scopes()).unwrap();
    assert_eq!(check.get(1, b"a/row").unwrap().unwrap(), b"foreign");
    assert_eq!(check.get(2, b"z/row").unwrap().unwrap(), b"private-aux");
    check.rollback().unwrap();
}

#[cfg(feature = "test-hooks")]
#[test]
fn publication_before_alias_capture_cannot_refresh_the_selected_source() {
    use mako_kv::runtime::successor_pause::{self, Point};
    let cluster = Cluster::new_sql_tables();
    let mut tx = begin(&cluster);
    let first = captured(&mut tx, main());
    tx.put_alias(&first, b"a/row", b"old").unwrap();
    let done = tx.commit_retaining();
    done.result.unwrap();
    let mut reader = done.reader.unwrap();
    let pause = successor_pause::arm(reader.id(), Point::BeforeAliasCapture).unwrap();
    let operation = std::thread::spawn(move || {
        let error = reader
            .begin_alias_successor(&first, WriteMode::Shared)
            .err()
            .unwrap();
        (reader, first, error)
    });
    pause.wait_reached();
    publish(&cluster, main(), b"a/row", b"foreign");
    drop(pause);
    let (mut reader, first, error) = operation.join().unwrap();
    assert_eq!(error.kind(), ErrorKind::Busy);
    assert_eq!(reader.get_alias(&first, b"a/row").unwrap().unwrap(), b"old");
}

#[test]
fn upgrading_an_exported_inherited_alias_keeps_both_immutable_bases() {
    let cluster = Cluster::new_sql_tables();
    publish(&cluster, main(), b"a/row", b"20");
    let mut seed = cluster.backend.begin_sql_scoped(main()).unwrap();
    let alias = capture(seed.as_mut(), main());
    seed.put_alias(&alias, b"a/row", b"21").unwrap();
    let source = seed.export_catalog_alias(&alias).unwrap();
    seed.commit().unwrap();
    let mut tx = source.begin_alias_session().unwrap();
    let alias = inherit(tx.as_mut(), main(), source.clone());
    let inherited = tx.export_catalog_alias(&alias).unwrap();
    assert_eq!(
        tx.admit_alias_write(&alias, WriteMode::Shared).unwrap(),
        WriteAdmission::Admitted
    );
    assert_eq!(tx.get_alias(&alias, b"a/row").unwrap().unwrap(), b"21");
    let current = tx.export_catalog_alias(&alias).unwrap();
    tx.put_alias(&alias, b"a/row", b"22").unwrap();
    tx.commit().unwrap();
    assert_eq!(inherited.get(1, b"a/row").unwrap().unwrap(), b"20");
    assert_eq!(current.get(1, b"a/row").unwrap().unwrap(), b"21");
    assert_eq!(source.get(1, b"a/row").unwrap().unwrap(), b"20");
    assert_eq!(inherited.outcome().unwrap(), Outcome::Commit);
}

#[test]
fn actual_legacy_reads_keep_their_original_base_alongside_later_aliases() {
    let cluster = Cluster::new_sql_tables();
    publish(&cluster, main(), b"a/row", b"20");
    let mut tx = begin(&cluster);
    assert_eq!(tx.get(1, b"a/row").unwrap().unwrap(), b"20");
    publish(&cluster, main(), b"a/row", b"30");
    let first = captured(&mut tx, main());
    // Keep the stale legacy observation read-only; native writer admission
    // may reject its read set before a later commit would validate it.
    let done = tx.rollback_retaining();
    done.result.unwrap();
    let mut reader = done.reader.unwrap();
    assert_eq!(reader.get(1, b"a/row").unwrap().unwrap(), b"20");
    assert_eq!(reader.get_alias(&first, b"a/row").unwrap().unwrap(), b"30");
    let mut next = reader
        .begin_alias_successor(&first, WriteMode::Reserved)
        .unwrap();
    let selected = next.successor_alias(&first).unwrap();
    assert_eq!(
        next.exclude_alias_readers(&selected).unwrap(),
        ReaderExclusion::Pending
    );
    next.rollback().unwrap();
}
