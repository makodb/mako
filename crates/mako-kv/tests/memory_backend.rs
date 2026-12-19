#[path = "support/memory_backend.rs"]
mod memory_backend;
use mako_kv::{
    AliasCapture, Backend, Bound, CatalogAlias, ErrorKind, Outcome, Session, SqlScope,
    WriteAdmission, WriteMode,
};
use memory_backend::MemoryBackend;

fn scope() -> SqlScope {
    SqlScope::new(1, b"db/".to_vec()).unwrap()
}
fn attempt(backend: &MemoryBackend) -> Box<dyn Session> {
    let mut attempt = backend.begin_sql_scoped(scope()).unwrap();
    attempt.capture_read_view().unwrap();
    attempt
}
fn alias(attempt: &mut dyn Session) -> CatalogAlias {
    match attempt.capture_catalog_alias(scope()).unwrap() {
        AliasCapture::Ready(alias) => alias,
        other => panic!("unexpected capture: {other:?}"),
    }
}

#[test]
fn publication_receipt_certifies_only_known_commits_without_foreign_writes() {
    for mode in ["commit", "abort", "foreign", "lost"] {
        let backend = MemoryBackend::new([1]);
        let mut writer = attempt(&backend);
        let handle = alias(writer.as_mut());
        let receipt = writer.track_catalog_publication(&handle).unwrap().unwrap();
        assert_eq!(receipt.base(), &writer.catalog_snapshot(&handle).unwrap());
        assert!(matches!(receipt.committed(), Err(error) if error.kind() == ErrorKind::Busy));
        writer.put_alias(&handle, b"db/key", b"local").unwrap();
        if mode == "abort" {
            writer.rollback().unwrap();
            assert_eq!(receipt.committed().unwrap(), None);
            continue;
        }
        if mode == "lost" {
            backend.lose_next_commit_reply();
        }
        let id = writer.id();
        let result = writer.commit();
        if mode == "lost" {
            assert!(matches!(result, Err(error) if error.kind() == ErrorKind::UnknownCommit));
            assert_eq!(backend.resolve(id).unwrap(), Outcome::Commit);
            assert!(
                matches!(receipt.committed(), Err(error) if error.kind() == ErrorKind::UnknownCommit)
            );
            continue;
        }
        result.unwrap();
        let published = receipt.committed().unwrap().unwrap();
        assert_ne!(receipt.base(), &published);
        let mut next = attempt(&backend);
        let next_alias = alias(next.as_mut());
        assert_eq!(next.catalog_snapshot(&next_alias).unwrap(), published);
        if mode == "foreign" {
            next.put_alias(&next_alias, b"db/other", b"foreign")
                .unwrap();
            next.commit().unwrap();
            assert_eq!(receipt.committed().unwrap(), None);
        } else {
            next.rollback().unwrap();
            assert_eq!(receipt.committed().unwrap(), Some(published));
        }
    }
}

#[test]
fn catalog_snapshot_tracks_the_captured_base_after_completion_and_publication() {
    let backend = MemoryBackend::new([1]);
    let mut first = attempt(&backend);
    let handle = alias(first.as_mut());
    let original = first.catalog_snapshot(&handle).unwrap();
    let mut writer = attempt(&backend);
    let write_alias = alias(writer.as_mut());
    assert_eq!(writer.catalog_snapshot(&write_alias).unwrap(), original);
    writer.put_alias(&write_alias, b"db/key", b"new").unwrap();
    // The descriptor deliberately excludes private effects.
    assert_eq!(writer.catalog_snapshot(&write_alias).unwrap(), original);
    writer.commit().unwrap();
    assert_eq!(first.catalog_snapshot(&handle).unwrap(), original);
    assert_eq!(first.get_alias(&handle, b"db/key").unwrap(), None);
    first.rollback().unwrap();
    let mut later = attempt(&backend);
    let later_alias = alias(later.as_mut());
    assert_ne!(later.catalog_snapshot(&later_alias).unwrap(), original);
    assert_eq!(
        later.get_alias(&later_alias, b"db/key").unwrap(),
        Some(b"new".to_vec())
    );
    later.rollback().unwrap();
}

#[test]
fn catalog_snapshot_survives_read_completion_and_aborted_writers_without_changing() {
    let backend = MemoryBackend::new([1]);
    let mut first = attempt(&backend);
    let handle = alias(first.as_mut());
    let original = first.catalog_snapshot(&handle).unwrap();
    first.commit().unwrap();
    let mut aborted = attempt(&backend);
    let handle = alias(aborted.as_mut());
    aborted.put_alias(&handle, b"db/key", b"aborted").unwrap();
    aborted.rollback().unwrap();
    let mut staged = mako_kv::staged::StagedSession::begin_sql_scoped(
        &backend,
        scope(),
        mako_kv::staged::Limits::default(),
    )
    .unwrap();
    let AliasCapture::Ready(handle) = staged.capture_catalog_alias(scope()).unwrap() else {
        panic!("capture refused")
    };
    assert_eq!(staged.catalog_snapshot(&handle).unwrap(), original);
    staged.rollback().unwrap();
}

#[test]
fn catalog_snapshot_rejects_foreign_aliases_and_invalid_participant_sets() {
    let backend = MemoryBackend::new([1]);
    let mut first = attempt(&backend);
    let handle = alias(first.as_mut());
    let mut second = attempt(&backend);
    assert_eq!(
        second.catalog_snapshot(&handle).unwrap_err().kind(),
        ErrorKind::InvalidArgument
    );
    for participants in [
        vec![],
        vec![(1, 1, 0, 0), (1, 1, 0, 0)],
        vec![(2, 1, 0, 0), (1, 1, 0, 0)],
        vec![(0, 0, 1, 7)],
    ] {
        assert!(mako_kv::CatalogSnapshot::new(scope(), participants).is_err());
    }
    let snapshot = mako_kv::CatalogSnapshot::new(scope(), vec![(0, 1, 1, 7)]).unwrap();
    assert_ne!(
        snapshot,
        mako_kv::CatalogSnapshot::new(scope(), vec![(0, 2, 1, 7)]).unwrap()
    );
    assert_ne!(
        snapshot,
        mako_kv::CatalogSnapshot::new(scope(), vec![(0, 1, 2, 7)]).unwrap()
    );
    assert_ne!(
        snapshot,
        mako_kv::CatalogSnapshot::new(
            SqlScope::new(1, b"other/".to_vec()).unwrap(),
            vec![(0, 1, 1, 7)]
        )
        .unwrap()
    );
    first.rollback().unwrap();
    second.rollback().unwrap();
}

#[test]
fn alias_exclusion_waits_for_exported_readers_and_blocks_new_captures() {
    use mako_kv::ReaderExclusion::{Granted, Pending};
    for commit in [false, true] {
        let backend = MemoryBackend::new([1]);
        let mut reader = attempt(&backend);
        let old = alias(reader.as_mut());
        let view = reader.export_catalog_alias(&old).unwrap();
        let mut writer = attempt(&backend);
        let handle = alias(writer.as_mut());
        let id = writer.id();
        assert_eq!(
            writer.exclude_alias_readers(&handle).unwrap_err().kind(),
            ErrorKind::InvalidArgument
        );
        assert_eq!(
            writer
                .admit_alias_write(&handle, WriteMode::Reserved)
                .unwrap(),
            WriteAdmission::Admitted
        );
        writer.put_alias(&handle, b"db/key", b"value").unwrap();
        assert_eq!(writer.exclude_alias_readers(&handle).unwrap(), Pending);
        assert_eq!(reader.get_alias(&old, b"db/key").unwrap(), None);
        reader.commit().unwrap();
        let held = view.clone();
        drop(view);
        assert_eq!(held.get(1, b"db/key").unwrap(), None);
        assert_eq!(writer.exclude_alias_readers(&handle).unwrap(), Pending);
        let mut blocked = backend.begin_sql_scoped(scope()).unwrap();
        assert!(blocked.capture_read_view().is_err());
        assert!(matches!(
            writer.capture_catalog_alias(scope()).unwrap(),
            AliasCapture::Blocked
        ));
        let other = SqlScope::new(1, b"other/".to_vec()).unwrap();
        let mut outside = backend.begin_sql_scoped(other.clone()).unwrap();
        outside.capture_read_view().unwrap();
        assert!(matches!(
            outside.capture_catalog_alias(other).unwrap(),
            AliasCapture::Ready(_)
        ));
        drop(held);
        assert_eq!(writer.exclude_alias_readers(&handle).unwrap(), Granted);
        assert_eq!(writer.exclude_alias_readers(&handle).unwrap(), Granted);
        assert!(blocked.capture_read_view().is_err());
        let expected = if commit {
            backend.lose_next_commit_reply();
            assert_eq!(
                writer.commit().unwrap_err().kind(),
                ErrorKind::UnknownCommit
            );
            Outcome::Commit
        } else {
            backend.lose_next_rollback_reply();
            assert_eq!(
                writer.rollback().unwrap_err().kind(),
                ErrorKind::UnknownCommit
            );
            Outcome::Abort
        };
        assert_eq!(backend.resolve(id).unwrap(), expected);
        blocked.capture_read_view().unwrap();
        assert_eq!(
            blocked.get(1, b"db/key").unwrap(),
            commit.then(|| b"value".to_vec())
        );
        assert!(backend.unavailable_contracts().is_empty());
    }
}

#[test]
fn pending_alias_cannot_publish_or_extend_foreign_reader_scopes() {
    use mako_kv::{CatalogAdmission, ReaderExclusion, SqlScopes};
    let backend = MemoryBackend::new([1]);
    let reader = attempt(&backend);
    let mut writer = attempt(&backend);
    let handle = alias(writer.as_mut());
    let id = writer.id();
    assert_eq!(
        writer
            .admit_alias_write(&handle, WriteMode::Reserved)
            .unwrap(),
        WriteAdmission::Admitted
    );
    writer.put_alias(&handle, b"db/key", b"private").unwrap();
    assert_eq!(
        writer.exclude_alias_readers(&handle).unwrap(),
        ReaderExclusion::Pending
    );
    let unrelated = SqlScope::new(1, b"other/".to_vec()).unwrap();
    let mut outside = backend.begin_sql_scoped(unrelated.clone()).unwrap();
    outside.capture_read_view().unwrap();
    let desired = SqlScopes::new(vec![scope(), unrelated.clone()]).unwrap();
    assert_eq!(
        outside.extend_catalog_scopes(desired.clone()).unwrap(),
        CatalogAdmission::Blocked
    );
    assert_eq!(outside.sql_scope(), Some(unrelated));
    // A direct KV caller must not bypass the pending gate with commit().
    assert_eq!(writer.commit().unwrap_err().kind(), ErrorKind::Busy);
    assert_eq!(backend.resolve(id).unwrap(), Outcome::Abort);
    assert_eq!(
        outside.extend_catalog_scopes(desired).unwrap(),
        CatalogAdmission::Admitted
    );
    assert_eq!(outside.get(1, b"db/key").unwrap(), None);
    reader.rollback().unwrap();
}

#[test]
fn alias_exclusion_counts_siblings_and_releases_pending_on_drop() {
    let backend = MemoryBackend::new([1]);
    let mut writer = attempt(&backend);
    let handle = alias(writer.as_mut());
    let sibling = alias(writer.as_mut());
    assert_eq!(
        writer
            .admit_alias_write(&handle, WriteMode::Reserved)
            .unwrap(),
        WriteAdmission::Admitted
    );
    assert_eq!(
        writer.exclude_alias_readers(&sibling).unwrap_err().kind(),
        ErrorKind::InvalidArgument
    );
    assert_eq!(
        writer.exclude_alias_readers(&handle).unwrap(),
        mako_kv::ReaderExclusion::Pending
    );
    let id = writer.id();
    drop(writer);
    assert_eq!(backend.resolve(id).unwrap(), Outcome::Abort);
    attempt(&backend).commit().unwrap();
}

#[test]
fn alias_exclusion_exempts_only_the_confirmed_source() {
    use mako_kv::ReaderExclusion::{Granted, Pending};
    let backend = MemoryBackend::new([1]);
    let mut reader = attempt(&backend);
    let handle = alias(reader.as_mut());
    let source = reader.export_catalog_alias(&handle).unwrap();
    reader.commit().unwrap();
    let mut peer = attempt(&backend);
    let other = peer.export_read_view().unwrap();
    peer.commit().unwrap();
    let mut writer = attempt(&backend);
    let AliasCapture::Ready(handle) = writer
        .inherit_catalog_alias(scope(), source.clone())
        .unwrap()
    else {
        panic!("expected inherited alias")
    };
    assert_eq!(
        writer
            .admit_alias_write(&handle, WriteMode::Reserved)
            .unwrap(),
        WriteAdmission::Admitted
    );
    assert_eq!(writer.exclude_alias_readers(&handle).unwrap(), Pending);
    drop(other);
    assert_eq!(writer.exclude_alias_readers(&handle).unwrap(), Granted);
    writer.rollback().unwrap();
    source.check().unwrap();
}

#[test]
fn alias_connection_exclusion_exempts_only_the_bound_membership() {
    use mako_kv::ReaderExclusion::{Granted, Pending};
    for commit in [false, true] {
        let backend = MemoryBackend::new([1]);
        let mut connection = attempt(&backend);
        let source = alias(connection.as_mut());
        let own = connection.export_alias_connection(&source).unwrap();
        connection.commit().unwrap();
        let mut peer = attempt(&backend);
        let idle = peer.export_connection().unwrap();
        peer.commit().unwrap();
        let mut writer = attempt(&backend);
        let target = alias(writer.as_mut());
        writer.bind_alias_connection(&target, own.clone()).unwrap();
        assert!(writer.bind_alias_connection(&target, idle.clone()).is_err());
        assert_eq!(
            writer
                .admit_alias_write(&target, WriteMode::Reserved)
                .unwrap(),
            WriteAdmission::Admitted
        );
        // Idempotent retry keeps the original source even after admission.
        writer.bind_alias_connection(&target, own.clone()).unwrap();
        assert_eq!(
            writer
                .exclude_alias_connections(&target)
                .unwrap_err()
                .kind(),
            ErrorKind::InvalidArgument
        );
        assert_eq!(writer.exclude_alias_readers(&target).unwrap(), Granted);
        assert_eq!(writer.exclude_alias_connections(&target).unwrap(), Pending);
        let mut late = backend.begin_sql_scoped(scope()).unwrap();
        assert!(late.capture_read_view().is_err());
        let clone = idle.clone();
        drop(idle);
        assert_eq!(writer.exclude_alias_connections(&target).unwrap(), Pending);
        drop(clone);
        assert_eq!(writer.exclude_alias_connections(&target).unwrap(), Granted);
        assert_eq!(writer.exclude_alias_connections(&target).unwrap(), Granted);
        assert!(late.capture_read_view().is_err());
        if commit {
            writer.commit().unwrap();
        } else {
            writer.rollback().unwrap();
        }
        late.capture_read_view().unwrap();
        own.check().unwrap();
        assert!(backend.unavailable_contracts().is_empty());
    }
}

#[test]
fn connection_exclusion_cannot_skip_pending_readers_or_release_foreign_members() {
    use mako_kv::ReaderExclusion::{Granted, Pending};
    let backend = MemoryBackend::new([1]);
    let mut peer = attempt(&backend);
    let sibling = alias(peer.as_mut());
    let membership = peer.export_alias_connection(&sibling).unwrap();
    let mut writer = attempt(&backend);
    let target = alias(writer.as_mut());
    assert!(writer
        .bind_alias_connection(&target, membership.clone())
        .is_err());
    writer
        .admit_alias_write(&target, WriteMode::Reserved)
        .unwrap();
    assert_eq!(writer.exclude_alias_readers(&target).unwrap(), Pending);
    assert_eq!(
        writer
            .exclude_alias_connections(&target)
            .unwrap_err()
            .kind(),
        ErrorKind::Busy
    );
    peer.commit().unwrap();
    assert!(writer
        .bind_alias_connection(&target, membership.clone())
        .is_err());
    assert_eq!(writer.exclude_alias_readers(&target).unwrap(), Granted);
    assert_eq!(writer.exclude_alias_connections(&target).unwrap(), Pending);
    writer.put_alias(&target, b"db/key", b"private").unwrap();
    assert_eq!(writer.commit().unwrap_err().kind(), ErrorKind::Busy);
    membership.check().unwrap();
    let mut fresh = attempt(&backend);
    assert_eq!(fresh.get(1, b"db/key").unwrap(), None);
}

#[test]
fn unavailable_contracts_remain_visible_after_errors_are_consumed() {
    let backend = MemoryBackend::new([1]);
    let mut transaction = attempt(&backend);
    let catalog = alias(transaction.as_mut());
    let view = transaction.export_catalog_alias(&catalog).unwrap();
    assert_eq!(
        backend.checkpoint_sql(scope()).unwrap_err().kind(),
        ErrorKind::NotSupported
    );
    assert_eq!(
        transaction.exclude_readers().unwrap_err().kind(),
        ErrorKind::NotSupported
    );
    assert_eq!(
        transaction.exclude_connections().unwrap_err().kind(),
        ErrorKind::NotSupported
    );
    transaction.commit().unwrap();
    assert_eq!(
        view.begin_successor().err().unwrap().kind(),
        ErrorKind::NotSupported
    );
    assert_eq!(
        view.begin_successor_mode(WriteMode::Reserved)
            .err()
            .unwrap()
            .kind(),
        ErrorKind::NotSupported
    );
    // Later successful work must not hide a missing contract from the fixture.
    attempt(&backend).rollback().unwrap();
    assert_eq!(backend.unavailable_contracts().len(), 5);
}

#[test]
fn aliases_reject_other_attempts_and_scope_escapes() {
    let backend = MemoryBackend::new([1]);
    let mut first = attempt(&backend);
    let handle = alias(first.as_mut());
    let mut second = attempt(&backend);
    let _ = alias(second.as_mut());
    assert_eq!(
        second.get_alias(&handle, b"db/key").unwrap_err().kind(),
        ErrorKind::InvalidArgument
    );
    assert_eq!(
        first
            .put_alias(&handle, b"other/key", b"bad")
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidArgument
    );
    assert!(first
        .scan_alias_page(&handle, Bound::Unbounded, Bound::Unbounded, false)
        .is_err());
    let mut ordinary = backend.begin().unwrap();
    ordinary.capture_read_view().unwrap();
    assert!(ordinary.get(1, b"db/key").is_err());
    assert!(ordinary.put(1, b"db/key", b"bad").is_err());
    assert!(ordinary
        .scan(1, Bound::Unbounded, Bound::Unbounded, false, 1)
        .is_err());
    first.rollback().unwrap();
    second.rollback().unwrap();
    ordinary.rollback().unwrap();
}

#[test]
fn stale_alias_keeps_its_snapshot_and_refuses_writes() {
    let backend = MemoryBackend::new([1]);
    let mut old = attempt(&backend);
    let old_alias = alias(old.as_mut());
    let mut writer = attempt(&backend);
    writer.put(1, b"db/key", b"new").unwrap();
    writer.commit().unwrap();
    assert_eq!(old.get_alias(&old_alias, b"db/key").unwrap(), None);
    assert_eq!(
        old.admit_alias_write(&old_alias, WriteMode::Shared)
            .unwrap(),
        WriteAdmission::SnapshotChanged
    );
    old.commit().unwrap();
}

#[test]
fn readonly_alias_continuation_preserves_successor_eligibility() {
    let backend = MemoryBackend::new([1]);
    let mut source = attempt(&backend);
    let handle = alias(source.as_mut());
    let original = source.export_catalog_alias(&handle).unwrap();
    source.put_alias(&handle, b"db/key", b"own").unwrap();
    source.commit().unwrap();
    let mut reader = original.begin_alias_session().unwrap();
    reader.capture_read_view().unwrap();
    let AliasCapture::Ready(handle) = reader.inherit_catalog_alias(scope(), original).unwrap()
    else {
        panic!("inherit refused")
    };
    let continued = reader.export_catalog_alias(&handle).unwrap();
    reader.commit().unwrap();
    let mut writer = continued.begin_alias_session().unwrap();
    writer.capture_read_view().unwrap();
    let AliasCapture::Ready(handle) = writer.inherit_catalog_alias(scope(), continued).unwrap()
    else {
        panic!("inherit refused")
    };
    assert_eq!(
        writer
            .admit_alias_write(&handle, WriteMode::Shared)
            .unwrap(),
        WriteAdmission::Admitted
    );
    assert_eq!(
        writer.get_alias(&handle, b"db/key").unwrap(),
        Some(b"own".to_vec())
    );
    writer.rollback().unwrap();
}

#[test]
fn reserved_writer_refusal_and_release_preserve_the_reader() {
    let backend = MemoryBackend::new([1]);
    let mut first = attempt(&backend);
    let first_alias = alias(first.as_mut());
    let mut second = attempt(&backend);
    let second_alias = alias(second.as_mut());
    assert_eq!(
        first
            .admit_alias_write(&first_alias, WriteMode::Reserved)
            .unwrap(),
        WriteAdmission::Admitted
    );
    assert_eq!(
        second
            .admit_alias_write(&second_alias, WriteMode::Shared)
            .unwrap(),
        WriteAdmission::WriterBusy
    );
    assert_eq!(second.get_alias(&second_alias, b"db/key").unwrap(), None);
    first.rollback().unwrap();
    assert_eq!(
        second
            .admit_alias_write(&second_alias, WriteMode::Shared)
            .unwrap(),
        WriteAdmission::Admitted
    );
    second.rollback().unwrap();
}

#[test]
fn retained_base_excludes_own_writes_and_successor_includes_them() {
    let backend = MemoryBackend::new([1]);
    let mut source = attempt(&backend);
    let handle = alias(source.as_mut());
    let view = source.export_catalog_alias(&handle).unwrap();
    assert_eq!(view.check().unwrap_err().kind(), ErrorKind::Busy);
    source.put_alias(&handle, b"db/key", b"own").unwrap();
    source.commit().unwrap();
    assert_eq!(view.get(1, b"db/key").unwrap(), None);
    assert_eq!(view.outcome().unwrap(), Outcome::Commit);
    let mut successor = view.begin_alias_session().unwrap();
    successor.capture_read_view().unwrap();
    let AliasCapture::Ready(next) = successor
        .inherit_catalog_alias(scope(), view.clone())
        .unwrap()
    else {
        panic!("inherit refused")
    };
    assert_eq!(successor.get_alias(&next, b"db/key").unwrap(), None);
    assert_eq!(
        successor
            .admit_alias_write(&next, WriteMode::Shared)
            .unwrap(),
        WriteAdmission::Admitted
    );
    assert_eq!(
        successor.get_alias(&next, b"db/key").unwrap(),
        Some(b"own".to_vec())
    );
    successor.rollback().unwrap();
}

#[test]
fn lost_commit_reply_never_reactivates_retained_handles() {
    let backend = MemoryBackend::new([1]);
    let mut source = attempt(&backend);
    let handle = alias(source.as_mut());
    let view = source.export_catalog_alias(&handle).unwrap();
    let membership = source.export_alias_connection(&handle).unwrap();
    source.put_alias(&handle, b"db/key", b"committed").unwrap();
    backend.lose_next_commit_reply();
    let id = source.id();
    let error = source.commit().unwrap_err();
    assert_eq!(error.kind(), ErrorKind::UnknownCommit);
    assert_eq!(error.transaction_id(), Some(id));
    assert_eq!(backend.resolve(id).unwrap(), Outcome::Commit);
    assert_eq!(view.check().unwrap_err().kind(), ErrorKind::UnknownCommit);
    assert_eq!(
        membership.check().unwrap_err().kind(),
        ErrorKind::UnknownCommit
    );
    let metadata = backend.read_sql_metadata(scope(), b"db/key").unwrap();
    assert_eq!(metadata.value, Some(b"committed".to_vec()));
    assert_eq!(
        backend.resolve(metadata.transaction).unwrap(),
        Outcome::Commit
    );
}

#[test]
fn shared_writer_conflict_aborts_atomically_and_scan_respects_bounds() {
    let backend = MemoryBackend::new([1]);
    let mut first = attempt(&backend);
    let mut second = attempt(&backend);
    for key in [b"db/a", b"db/b", b"db/c"] {
        first.put(1, key, key).unwrap();
    }
    second.put(1, b"db/d", b"discard").unwrap();
    let id = second.id();
    first.commit().unwrap();
    assert_eq!(second.commit().unwrap_err().kind(), ErrorKind::Busy);
    assert_eq!(backend.resolve(id).unwrap(), Outcome::Abort);
    let mut reader = attempt(&backend);
    assert_eq!(reader.get(1, b"db/d").unwrap(), None);
    let rows = reader
        .scan(
            1,
            Bound::Excluded(b"db/a".to_vec()),
            Bound::Included(b"db/c".to_vec()),
            true,
            2,
        )
        .unwrap();
    assert_eq!(
        rows.iter()
            .map(|row| row.key.as_slice())
            .collect::<Vec<_>>(),
        [b"db/c", b"db/b"]
    );
    reader.commit().unwrap();
}

#[test]
fn snapshot_ranges_preserve_empty_bounds_table_edges_and_private_changes() {
    use Bound::{Excluded, Included, Unbounded};
    let backend = MemoryBackend::new([]);
    let begin = || {
        let mut txn = backend.begin().unwrap();
        txn.capture_read_view().unwrap();
        txn
    };
    let mut writer = begin();
    for table in [1, 2, u64::MAX] {
        for key in [b"".as_slice(), b"a", b"b", b"c", &[255]] {
            writer.put(table, key, key).unwrap();
        }
    }
    writer.commit().unwrap();
    let mut reader = begin();
    for table in [1, 2, u64::MAX] {
        for reverse in [true, false] {
            for (lower, upper) in [
                (Excluded(vec![]), Excluded(vec![])),
                (Included(b"b".to_vec()), Included(b"a".to_vec())),
                (Unbounded, Excluded(vec![])),
                (Excluded(b"b".to_vec()), Included(b"b".to_vec())),
            ] {
                assert!(reader
                    .scan(table, lower, upper, reverse, 5)
                    .unwrap()
                    .is_empty());
            }
            let rows = reader
                .scan(table, Unbounded, Unbounded, reverse, 10)
                .unwrap();
            assert_eq!(rows.len(), 5);
            let keys: Vec<_> = rows.into_iter().map(|r| r.key).collect();
            let mut expected = vec![vec![], vec![97], vec![98], vec![99], vec![255]];
            if reverse {
                expected.reverse();
            }
            assert_eq!(keys, expected);
        }
    }
    reader.delete(2, b"b").unwrap();
    reader.put(2, b"c", b"changed").unwrap();
    reader.put(2, b"bb", b"added").unwrap();
    let rows = reader
        .scan(
            2,
            Excluded(b"a".to_vec()),
            Included(b"c".to_vec()),
            false,
            2,
        )
        .unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].value, b"added");
    assert_eq!(rows[1].value, b"changed");
    assert_eq!(
        reader
            .scan(1, Included(b"b".to_vec()), Unbounded, false, 1)
            .unwrap()[0]
            .value,
        b"b"
    );
    reader.rollback().unwrap();
}

#[test]
fn staged_alias_batches_resume_over_private_changes_and_byte_limits() {
    use mako_kv::staged::{PageLimits, StagedSession};
    let backend = MemoryBackend::new([1]);
    let mut first = attempt(&backend);
    let original = alias(first.as_mut());
    for key in [b"db/a", b"db/c", b"db/d", b"db/e"] {
        first.put_alias(&original, key, b"x").unwrap();
    }
    first.commit().unwrap();

    let mut tx = StagedSession::begin_sql_scoped(&backend, scope(), Default::default()).unwrap();
    let AliasCapture::Ready(handle) = tx.capture_catalog_alias(scope()).unwrap() else {
        panic!("capture refused")
    };
    tx.delete_alias(&handle, b"db/a").unwrap();
    tx.put_alias(&handle, b"db/b", b"y").unwrap();
    tx.put_alias(&handle, b"db/c", b"larger").unwrap();
    let start = Bound::Included(b"db/a".to_vec());
    let end = Bound::Included(b"db/e".to_vec());
    let small = PageLimits { rows: 4, bytes: 4 };
    let error = tx
        .scan_alias_batch(&handle, start.clone(), end.clone(), false, small)
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Incomplete);
    for reverse in [false, true] {
        let expected = tx
            .scan_alias(&handle, start.clone(), end.clone(), reverse, 16)
            .unwrap();
        assert_eq!(expected.len(), 4);
        for limits in [
            PageLimits { rows: 4, bytes: 10 },
            PageLimits {
                rows: 2,
                bytes: 100,
            },
        ] {
            let (mut lower, mut upper) = (start.clone(), end.clone());
            let mut offset = 0;
            loop {
                let rows = tx
                    .scan_alias_batch(&handle, lower.clone(), upper.clone(), reverse, limits)
                    .unwrap();
                let Some(row) = rows.last() else { break };
                assert!(rows.len() <= limits.rows);
                assert!(
                    rows.iter()
                        .map(|r| r.key.len() + r.value.len())
                        .sum::<usize>()
                        <= limits.bytes
                );
                for item in &rows {
                    assert_eq!(item.key, expected[offset].key);
                    assert_eq!(item.value, expected[offset].value);
                    offset += 1;
                }
                if reverse {
                    upper = Bound::Excluded(row.key.clone());
                } else {
                    lower = Bound::Excluded(row.key.clone());
                }
            }
            assert_eq!(offset, expected.len());
        }
    }
    tx.rollback().unwrap();
}
