//! Characterize the existing OCC API before qualifying SQL-visible reads.
//! Each history has explicit operation order, without timed writer races.
use mako_kv::{Backend, Bound, ErrorKind};

mod support;
#[path = "support/sql_metadata.rs"]
mod sql_metadata;
#[path = "support/startup.rs"]
mod startup;
use support::Cluster;
#[path = "support/reader_exclusion.rs"]
mod reader_exclusion;
#[path = "support/successor.rs"]
mod successor;
#[path = "support/writer_scopes.rs"]
mod writer_scopes;
#[path = "support/connection_leases.rs"]
mod connection_leases;
#[path = "support/worker_reuse.rs"]
mod worker_reuse;
#[path = "support/catalog_sessions.rs"]
mod catalog_sessions;
#[path = "support/catalog_extensions.rs"]
mod catalog_extensions;
#[path = "support/catalog_aliases.rs"]
mod catalog_aliases;

#[test]
fn child_node() {
    support::child_node();
}

#[test]
fn independently_admitted_staged_writers_commit_distinct_keys_on_both_shards() {
    use mako_kv::staged::{Limits, StagedSession};
    let cluster = Cluster::new();
    let mut left = StagedSession::begin(&cluster.backend, Limits::default()).unwrap();
    let mut right = StagedSession::begin(&cluster.backend, Limits::default()).unwrap();
    left.put(1, b"left", b"left-1").unwrap();
    left.put(2, b"left", b"left-2").unwrap();
    right.put(1, b"right", b"right-1").unwrap();
    right.put(2, b"right", b"right-2").unwrap();
    left.commit().unwrap();
    // The generation changed on both owners, but no dependency of right did.
    right.commit().unwrap();
    let mut check = cluster.backend.begin().unwrap();
    assert_eq!(check.get(1, b"left").unwrap().unwrap(), b"left-1");
    assert_eq!(check.get(2, b"left").unwrap().unwrap(), b"left-2");
    assert_eq!(check.get(1, b"right").unwrap().unwrap(), b"right-1");
    assert_eq!(check.get(2, b"right").unwrap().unwrap(), b"right-2");
    check.commit().unwrap();
}

#[test]
fn write_admission_does_not_publish_or_reserve_and_conflicts_still_abort() {
    use mako_kv::staged::{Limits, StagedSession};
    let cluster = Cluster::new();
    let mut writer = StagedSession::begin(&cluster.backend, Limits::default()).unwrap();
    writer.put(1, b"same", b"private").unwrap();
    let mut other = cluster.backend.begin().unwrap();
    assert_eq!(other.get(1, b"same").unwrap(), None);
    other.put(1, b"same", b"other").unwrap();
    other.commit().unwrap();
    let completion = writer.commit_retaining();
    assert_eq!(completion.result.unwrap_err().kind(), ErrorKind::Busy);
    assert_eq!(completion.outcome, Some(mako_kv::Outcome::Abort));
    assert_eq!(completion.reader.unwrap().get(1, b"same").unwrap(), None);
    let mut check = cluster.backend.begin().unwrap();
    assert_eq!(check.get(1, b"same").unwrap().unwrap(), b"other");
    check.commit().unwrap();
}

#[test]
fn admitted_staged_writer_still_validates_empty_range_dependencies() {
    use mako_kv::staged::{Limits, StagedSession};
    let cluster = Cluster::new();
    let mut writer = StagedSession::begin(&cluster.backend, Limits::default()).unwrap();
    assert!(writer
        .scan(1, Bound::Unbounded, Bound::Unbounded, false, 1)
        .unwrap()
        .is_empty());
    writer.put(2, b"dependent", b"must abort").unwrap();
    let mut other = cluster.backend.begin().unwrap();
    other.put(1, b"phantom", b"other").unwrap();
    other.commit().unwrap();
    assert_eq!(writer.commit().unwrap_err().kind(), ErrorKind::Busy);
    let mut check = cluster.backend.begin().unwrap();
    assert_eq!(check.get(2, b"dependent").unwrap(), None);
    check.commit().unwrap();
}

#[test]
fn rolled_back_admission_finishes_as_a_retained_reader_without_recapturing() {
    use mako_kv::staged::{Limits, StagedSession};
    let cluster = Cluster::new();
    let mut writer = StagedSession::begin(&cluster.backend, Limits::default()).unwrap();
    let mark = writer.savepoint().unwrap();
    writer.put(1, b"a", b"discard").unwrap();
    writer.rollback_to(mark).unwrap();
    let mut other = cluster.backend.begin().unwrap();
    other.put(1, b"a", b"later").unwrap();
    other.put(2, b"b", b"later").unwrap();
    other.commit().unwrap();
    let completion = writer.commit_retaining();
    completion.result.unwrap();
    let mut reader = completion.reader.unwrap();
    assert_eq!(reader.get(1, b"a").unwrap(), None);
    assert_eq!(reader.get(2, b"b").unwrap(), None);
}

#[test]
fn staged_retained_commit_overlays_own_rows_and_continues_the_original_cursor() {
    use mako_kv::staged::{Limits, PageLimits, StagedSession};
    let cluster = Cluster::new();
    let mut seed = cluster.backend.begin().unwrap();
    seed.put(1, b"a", b"base-a").unwrap();
    seed.put(1, b"b", b"base-b").unwrap();
    seed.put(2, b"x", b"base-x").unwrap();
    seed.commit().unwrap();
    let mut tx = StagedSession::begin(&cluster.backend, Limits::default()).unwrap();
    tx.put(1, b"a", b"own-a").unwrap();
    tx.delete(1, b"b").unwrap();
    tx.put(1, b"c", b"own-c").unwrap();
    tx.put(2, b"x", b"own-x").unwrap();
    let mut cursor = tx
        .cursor(1, Bound::Unbounded, Bound::Unbounded, false)
        .unwrap();
    assert_eq!(
        tx.page(
            &mut cursor,
            PageLimits {
                rows: 1,
                bytes: 1024
            }
        )
        .unwrap()
        .rows[0]
            .key,
        b"a"
    );
    let completion = tx.commit_retaining();
    completion.result.unwrap();
    assert_eq!(completion.outcome, Some(mako_kv::Outcome::Commit));
    let mut reader = completion.reader.unwrap();
    let mut later = cluster.backend.begin().unwrap();
    later.put(1, b"c", b"later-c").unwrap();
    later.put(1, b"d", b"later-d").unwrap();
    later.put(2, b"x", b"later-x").unwrap();
    later.commit().unwrap();
    let page = reader.page(&mut cursor, PageLimits::default()).unwrap();
    assert!(page.done);
    assert_eq!(page.rows.len(), 1);
    assert_eq!(page.rows[0].value, b"own-c");
    assert_eq!(reader.get(2, b"x").unwrap().unwrap(), b"own-x");
    assert_eq!(reader.get(1, b"b").unwrap(), None);
    assert_eq!(reader.get(1, b"d").unwrap(), None);
}

#[test]
fn staged_retained_abort_preserves_base_after_rollback_or_stale_flush() {
    use mako_kv::staged::{Limits, StagedSession};
    let cluster = Cluster::new();
    let mut seed = cluster.backend.begin().unwrap();
    seed.put(1, b"a", b"old").unwrap();
    seed.commit().unwrap();
    for commit in [false, true] {
        let mut tx = StagedSession::begin(&cluster.backend, Limits::default()).unwrap();
        let before = tx.get(1, b"a").unwrap();
        tx.put(1, b"a", b"discard").unwrap();
        tx.put(2, b"b", b"discard").unwrap();
        let mut later = cluster.backend.begin().unwrap();
        later.put(1, b"a", b"other").unwrap();
        later.commit().unwrap();
        let completion = if commit {
            tx.commit_retaining()
        } else {
            tx.rollback_retaining()
        };
        assert_eq!(completion.outcome, Some(mako_kv::Outcome::Abort));
        if commit {
            assert_eq!(completion.result.unwrap_err().kind(), ErrorKind::Busy);
        } else {
            completion.result.unwrap();
        }
        let mut reader = completion.reader.unwrap();
        assert_eq!(reader.get(1, b"a").unwrap(), before);
        assert_eq!(reader.get(2, b"b").unwrap(), None);
    }
}

#[cfg(feature = "test-hooks")]
#[test]
fn staged_retained_unknown_commit_has_no_reader_and_resolves_without_replay() {
    use mako_kv::staged::{Limits, StagedSession};
    let cluster = Cluster::new();
    let mut tx = StagedSession::begin(&cluster.backend, Limits::default()).unwrap();
    let id = tx.id();
    tx.put(1, b"a", b"committed").unwrap();
    tx.put(2, b"b", b"committed").unwrap();
    mako_kv::runtime::drop_next_commit_reply();
    let completion = tx.commit_retaining();
    let error = completion.result.unwrap_err();
    assert_eq!(error.kind(), ErrorKind::UnknownCommit);
    assert_eq!(error.transaction_id(), Some(id));
    assert_eq!(completion.outcome, None);
    assert!(completion.reader.is_none());
    assert_eq!(
        cluster.backend.resolve(id).unwrap(),
        mako_kv::Outcome::Commit
    );
    let mut later = cluster.backend.begin().unwrap();
    later.put(2, b"b", b"later").unwrap();
    later.commit().unwrap();
    assert_eq!(
        cluster.backend.resolve(id).unwrap(),
        mako_kv::Outcome::Commit
    );
    let mut check = cluster.backend.begin().unwrap();
    assert_eq!(check.get(2, b"b").unwrap().unwrap(), b"later");
    check.commit().unwrap();
}

#[test]
fn staged_committed_overlay_refuses_reads_after_an_unread_owner_restarts() {
    use mako_kv::staged::{Limits, StagedSession};
    let mut cluster = Cluster::new();
    let mut tx = StagedSession::begin(&cluster.backend, Limits::default()).unwrap();
    tx.put(1, b"own", b"committed").unwrap();
    let completion = tx.commit_retaining();
    completion.result.unwrap();
    let mut reader = completion.reader.unwrap();
    cluster.restart_peer();
    assert!(reader.get(1, b"own").is_err());
    let mut later = cluster.backend.begin().unwrap();
    later.put(2, b"later", b"healthy").unwrap();
    later.commit().unwrap();
    assert!(reader.get(1, b"own").is_err());
}

#[test]
fn retained_cursor_pages_cross_maximum_length_binary_keys_after_commit() {
    use mako_kv::staged::{Limits, PageLimits, StagedSession};
    let cluster = Cluster::new();
    let a = vec![0; 1024];
    let mut b = a.clone();
    b[1023] = 1;
    let mut seed = cluster.backend.begin().unwrap();
    seed.put(1, &a, b"a").unwrap();
    seed.put(1, &b, b"b").unwrap();
    seed.commit().unwrap();
    let mut tx = StagedSession::begin(&cluster.backend, Limits::default()).unwrap();
    let mut cursor = tx
        .cursor(
            1,
            Bound::Included(a.clone()),
            Bound::Included(b.clone()),
            false,
        )
        .unwrap();
    assert_eq!(
        tx.page(
            &mut cursor,
            PageLimits {
                rows: 1,
                bytes: 2048
            }
        )
        .unwrap()
        .rows[0]
            .key,
        a
    );
    let completion = tx.commit_retaining();
    completion.result.unwrap();
    let mut reader = completion.reader.unwrap();
    let page = reader.page(&mut cursor, PageLimits::default()).unwrap();
    assert!(page.done);
    assert_eq!(page.rows.len(), 1);
    assert_eq!(page.rows[0].key, b);
}

#[test]
fn queued_retained_reader_owns_the_cursor_after_the_writer_owner_is_dropped() {
    use mako_kv::{
        queued::{QueuedReader, QueuedSession},
        staged::{Limits, PageLimits},
    };
    use std::sync::Arc;
    let cluster = Cluster::new();
    let backend = Arc::new(cluster.backend);
    let (mut writer, started) = QueuedSession::begin(backend.clone(), Limits::default()).unwrap();
    started.wait().unwrap();
    writer
        .put(1, b"a".to_vec(), b"own-a".to_vec())
        .unwrap()
        .wait()
        .unwrap();
    writer
        .put(1, b"b".to_vec(), b"own-b".to_vec())
        .unwrap()
        .wait()
        .unwrap();
    let mut cursor = Some(
        writer
            .cursor(1, Bound::Unbounded, Bound::Unbounded, false)
            .unwrap()
            .wait()
            .unwrap(),
    );
    let (saved, first) = writer
        .page(
            &mut cursor,
            PageLimits {
                rows: 1,
                bytes: 1024,
            },
        )
        .unwrap()
        .wait()
        .unwrap();
    assert_eq!(first.unwrap().rows[0].key, b"a");
    let completion = writer.commit_retaining().unwrap().wait().unwrap();
    completion.result.unwrap();
    let mut reader = QueuedReader::new(completion.reader.unwrap()).unwrap();
    drop(writer);
    let mut later = backend.begin().unwrap();
    later.put(1, b"b", b"later").unwrap();
    later.commit().unwrap();
    drop(backend);
    cursor = Some(saved);
    let (_, next) = reader
        .page(&mut cursor, PageLimits::default())
        .unwrap()
        .wait()
        .unwrap();
    let page = next.unwrap();
    assert!(page.done);
    assert_eq!(page.rows[0].value, b"own-b");
}

#[test]
fn exported_reader_survives_commit_and_lane_reuse_without_including_own_writes() {
    let cluster = Cluster::new();
    let mut seed = cluster.backend.begin().unwrap();
    seed.put(1, b"a", b"old-a").unwrap();
    seed.put(2, b"b", b"old-b").unwrap();
    seed.commit().unwrap();
    let mut tx = cluster.backend.begin().unwrap();
    tx.capture_read_view().unwrap();
    let view = tx.export_read_view().unwrap();
    let same = tx.export_read_view().unwrap();
    assert!(std::sync::Arc::ptr_eq(&view, &same));
    assert_eq!(view.get(1, b"a").unwrap_err().kind(), ErrorKind::Busy);
    tx.put(1, b"a", b"own-a").unwrap();
    tx.put(2, b"new", b"own-new").unwrap();
    #[cfg(feature = "test-hooks")]
    let (epochs, cut) = {
        let epochs = cluster.backend.test_epoch_domain();
        let cut = epochs.cut().unwrap();
        (epochs, cut)
    };
    tx.commit().unwrap();
    for _ in 0..8 {
        let mut next = cluster.backend.begin().unwrap();
        next.put(2, b"b", b"later-b").unwrap();
        next.commit().unwrap();
    }
    assert_eq!(view.get(1, b"a").unwrap().unwrap(), b"old-a");
    assert_eq!(view.get(2, b"b").unwrap().unwrap(), b"old-b");
    assert_eq!(view.get(2, b"new").unwrap(), None);
    let rows = view
        .scan(2, Bound::Unbounded, Bound::Unbounded, true, 4096)
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].key, b"b");
    #[cfg(feature = "test-hooks")]
    assert!(!epochs.drained(cut).unwrap());
    drop(view);
    assert_eq!(same.get(1, b"a").unwrap().unwrap(), b"old-a");
    drop(same);
    #[cfg(feature = "test-hooks")]
    {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(6);
        while !epochs.drained(cut).unwrap() {
            assert!(
                std::time::Instant::now() < deadline,
                "last reader did not release its pin"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
}

#[test]
fn exported_reader_keeps_base_after_explicit_and_conflicting_abort() {
    let cluster = Cluster::new();
    let mut seed = cluster.backend.begin().unwrap();
    seed.put(1, b"a", b"old").unwrap();
    seed.commit().unwrap();
    for explicit in [true, false] {
        let mut tx = cluster.backend.begin().unwrap();
        tx.capture_read_view().unwrap();
        let before = tx.get(1, b"a").unwrap();
        let view = tx.export_read_view().unwrap();
        tx.put(1, b"a", b"aborted").unwrap();
        tx.put(2, b"absent", b"aborted").unwrap();
        let mut other = cluster.backend.begin().unwrap();
        other.put(1, b"a", b"other").unwrap();
        other.commit().unwrap();
        if explicit {
            tx.rollback().unwrap();
        } else {
            assert_eq!(tx.commit().unwrap_err().kind(), ErrorKind::Busy);
        }
        assert_eq!(view.get(1, b"a").unwrap(), before);
        assert_eq!(view.get(2, b"absent").unwrap(), None);
    }
}

#[test]
fn abandoned_export_fails_permanently_and_does_not_hold_a_lane() {
    let cluster = Cluster::new();
    let mut tx = cluster.backend.begin().unwrap();
    tx.capture_read_view().unwrap();
    let view = tx.export_read_view().unwrap();
    drop(tx);
    assert!(view.get(1, b"a").is_err());
    for _ in 0..8 {
        cluster.backend.begin().unwrap().rollback().unwrap();
    }
    assert!(view.get(1, b"a").is_err());
}

#[cfg(feature = "test-hooks")]
#[test]
fn exported_reader_cannot_reactivate_after_a_lost_commit_reply_is_resolved() {
    let cluster = Cluster::new();
    let mut tx = cluster.backend.begin().unwrap();
    tx.capture_read_view().unwrap();
    let view = tx.export_read_view().unwrap();
    let id = tx.id();
    tx.put(1, b"a", b"committed").unwrap();
    tx.put(2, b"b", b"committed").unwrap();
    mako_kv::runtime::drop_next_commit_reply();
    let error = tx.commit().unwrap_err();
    assert_eq!(error.kind(), ErrorKind::UnknownCommit);
    assert_eq!(error.transaction_id(), Some(id));
    assert!(view.get(1, b"a").is_err());
    assert_eq!(
        cluster.backend.resolve(id).unwrap(),
        mako_kv::Outcome::Commit
    );
    assert!(view.get(2, b"b").is_err());
    let mut next = cluster.backend.begin().unwrap();
    assert_eq!(next.get(1, b"a").unwrap().unwrap(), b"committed");
    assert_eq!(next.get(2, b"b").unwrap().unwrap(), b"committed");
    next.commit().unwrap();
}

#[test]
fn completed_reader_renews_while_idle_and_refuses_a_restarted_participant() {
    let mut cluster = Cluster::new();
    let mut tx = cluster.backend.begin().unwrap();
    tx.capture_read_view().unwrap();
    let view = tx.export_read_view().unwrap();
    tx.commit().unwrap();
    std::thread::sleep(std::time::Duration::from_secs(35));
    assert_eq!(view.get(2, b"absent").unwrap(), None);
    cluster.restart_peer();
    assert!(view.get(2, b"absent").is_err());
    let mut next = cluster.backend.begin().unwrap();
    next.put(2, b"absent", b"later").unwrap();
    next.commit().unwrap();
    assert!(view.get(2, b"absent").is_err());
}

#[cfg(feature = "test-hooks")]
#[test]
fn exported_reader_waits_for_every_physical_completion_acknowledgement() {
    let cluster = Cluster::new();
    let mut tx = cluster.backend.begin().unwrap();
    tx.capture_read_view().unwrap();
    let view = tx.export_read_view().unwrap();
    tx.put(1, b"a", b"new").unwrap();
    tx.put(2, b"b", b"new").unwrap();
    std::thread::scope(|scope| {
        let pause = mako_runtime::client::completion_pause::arm(tx.id(), 0).unwrap();
        let commit = scope.spawn(move || tx.commit());
        pause.wait(std::time::Duration::from_secs(10)).unwrap();
        assert_eq!(view.get(1, b"a").unwrap_err().kind(), ErrorKind::Busy);
        assert_eq!(view.get(2, b"b").unwrap_err().kind(), ErrorKind::Busy);
        pause.resume();
        commit.join().unwrap().unwrap();
    });
    assert_eq!(view.get(1, b"a").unwrap(), None);
    assert_eq!(view.get(2, b"b").unwrap(), None);
}

#[test]
fn exported_reader_owns_runtime_and_maintenance_after_backend_is_dropped() {
    let cluster = Cluster::new();
    let mut tx = cluster.backend.begin().unwrap();
    tx.capture_read_view().unwrap();
    let view = tx.export_read_view().unwrap();
    tx.rollback().unwrap();
    let remaining = cluster.release_backend();
    std::thread::sleep(std::time::Duration::from_secs(35));
    assert_eq!(view.get(1, b"absent").unwrap(), None);
    assert_eq!(view.get(2, b"absent").unwrap(), None);
    drop(view);
    drop(remaining);
}

#[test]
fn busy_exported_reader_keeps_every_captured_owner_alive() {
    let cluster = Cluster::new();
    let mut tx = cluster.backend.begin().unwrap();
    tx.capture_read_view().unwrap();
    let view = tx.export_read_view().unwrap();
    tx.commit().unwrap();
    let until = std::time::Instant::now() + std::time::Duration::from_secs(35);
    while std::time::Instant::now() < until {
        assert_eq!(view.get(1, b"absent").unwrap(), None);
    }
    assert_eq!(view.get(2, b"unread").unwrap(), None);
}

#[test]
fn legacy_points_can_expose_a_mixed_prefix_before_commit_rejects_it() {
    let cluster = Cluster::new();
    let mut seed = cluster.backend.begin().unwrap();
    seed.put(1, b"a", b"0").unwrap();
    seed.put(2, b"b", b"0").unwrap();
    seed.commit().unwrap();

    let mut reader = cluster.backend.begin().unwrap();
    assert_eq!(reader.get(1, b"a").unwrap(), Some(b"0".to_vec()));
    let mut writer = cluster.backend.begin().unwrap();
    writer.put(1, b"a", b"1").unwrap();
    writer.put(2, b"b", b"1").unwrap();
    writer.commit().unwrap();
    // The second participant opens its snapshot after the writer. (0, 1)
    // is not one of the committed states (0, 0) or (1, 1).
    assert_eq!(reader.get(2, b"b").unwrap(), Some(b"1".to_vec()));
    assert_eq!(reader.commit().unwrap_err().kind(), ErrorKind::Busy);
}

#[test]
fn legacy_late_participant_can_advance_the_view_and_commit() {
    let cluster = Cluster::new();
    let mut seed = cluster.backend.begin().unwrap();
    seed.put(1, b"a", b"0").unwrap();
    seed.put(2, b"b", b"0").unwrap();
    seed.commit().unwrap();

    let mut reader = cluster.backend.begin().unwrap();
    assert_eq!(reader.get(1, b"a").unwrap(), Some(b"0".to_vec()));
    let mut writer = cluster.backend.begin().unwrap();
    writer.put(2, b"b", b"1").unwrap();
    writer.commit().unwrap();
    assert_eq!(reader.get(2, b"b").unwrap(), Some(b"1".to_vec()));
    // A serializable order can place this reader after the writer. That is
    // different from fixing the view when the reader first observed a.
    reader.commit().unwrap();
}

#[test]
fn legacy_absence_can_escape_before_a_late_participant_is_read() {
    let cluster = Cluster::new();
    let mut seed = cluster.backend.begin().unwrap();
    seed.put(2, b"marker", b"0").unwrap();
    seed.commit().unwrap();

    let mut reader = cluster.backend.begin().unwrap();
    assert_eq!(reader.get(1, b"absent").unwrap(), None);
    let mut writer = cluster.backend.begin().unwrap();
    writer.put(1, b"absent", b"present").unwrap();
    writer.put(2, b"marker", b"1").unwrap();
    writer.commit().unwrap();
    assert_eq!(reader.get(2, b"marker").unwrap(), Some(b"1".to_vec()));
    assert_eq!(reader.commit().unwrap_err().kind(), ErrorKind::Busy);
}

#[test]
fn legacy_empty_range_can_escape_before_a_late_participant_is_scanned() {
    let cluster = Cluster::new();
    let mut seed = cluster.backend.begin().unwrap();
    seed.put(2, b"marker", b"0").unwrap();
    seed.commit().unwrap();

    let mut reader = cluster.backend.begin().unwrap();
    assert!(reader
        .scan(1, Bound::Unbounded, Bound::Unbounded, false, 1)
        .unwrap()
        .is_empty());
    let mut writer = cluster.backend.begin().unwrap();
    writer.put(1, b"phantom", b"present").unwrap();
    writer.put(2, b"marker", b"1").unwrap();
    writer.commit().unwrap();
    let rows = reader
        .scan(2, Bound::Unbounded, Bound::Unbounded, false, 1)
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].value, b"1");
    assert_eq!(reader.commit().unwrap_err().kind(), ErrorKind::Busy);
}

#[test]
fn legacy_local_scan_pages_keep_the_engine_read_contract() {
    let cluster = Cluster::new();
    let mut seed = cluster.backend.begin().unwrap();
    seed.put(1, b"a", b"0").unwrap();
    seed.put(1, b"b", b"0").unwrap();
    seed.commit().unwrap();

    let mut reader = cluster.backend.begin().unwrap();
    let first = reader
        .scan(1, Bound::Unbounded, Bound::Unbounded, false, 1)
        .unwrap();
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].key, b"a");
    assert_eq!(first[0].value, b"0");
    let mut writer = cluster.backend.begin().unwrap();
    writer.put(1, b"a", b"1").unwrap();
    writer.put(1, b"b", b"1").unwrap();
    writer.commit().unwrap();
    let second = reader.scan(
        1,
        Bound::Excluded(b"a".to_vec()),
        Bound::Unbounded,
        false,
        1,
    );
    if matches!(
        cluster.reopen_config().engine,
        mako_runtime::node::EngineConfig::RocksDb { masstree: true, .. }
    ) {
        // Ordinary Masstree OCC rereads the first page's lookahead row and
        // rejects its changed version. It has no implicit retained view.
        assert_eq!(second.unwrap_err().kind(), ErrorKind::Busy);
    } else {
        // Rocks retains a local participant snapshot, but final OCC still
        // certifies it. Neither path promises SQL's fixed distributed view.
        let second = second.unwrap();
        assert_eq!(second.len(), 1);
        assert_eq!(second[0].key, b"b");
        assert_eq!(second[0].value, b"0");
    }
    assert_eq!(reader.commit().unwrap_err().kind(), ErrorKind::Busy);
}

#[test]
fn retained_local_scan_pages_keep_the_snapshot_and_commit_after_a_writer() {
    let cluster = Cluster::new();
    let mut seed = cluster.backend.begin().unwrap();
    seed.put(1, b"a", b"0").unwrap();
    seed.put(1, b"b", b"0").unwrap();
    seed.commit().unwrap();

    let mut reader = cluster.backend.begin().unwrap();
    reader.capture_read_view().unwrap();
    let first = reader
        .scan(1, Bound::Unbounded, Bound::Unbounded, false, 1)
        .unwrap();
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].key, b"a");
    assert_eq!(first[0].value, b"0");
    let mut writer = cluster.backend.begin().unwrap();
    writer.put(1, b"a", b"1").unwrap();
    writer.put(1, b"b", b"1").unwrap();
    writer.put(1, b"c", b"new").unwrap();
    writer.commit().unwrap();
    let second = reader
        .scan(
            1,
            Bound::Excluded(b"a".to_vec()),
            Bound::Unbounded,
            false,
            1,
        )
        .unwrap();
    assert_eq!(second.len(), 1);
    assert_eq!(second[0].key, b"b");
    assert_eq!(second[0].value, b"0");
    assert!(reader
        .scan(
            1,
            Bound::Excluded(b"b".to_vec()),
            Bound::Unbounded,
            false,
            1
        )
        .unwrap()
        .is_empty());
    reader.commit().unwrap();
}

#[test]
fn retained_view_keeps_unread_points_absence_and_ranges_after_a_distributed_writer() {
    let cluster = Cluster::new();
    let mut seed = cluster.backend.begin().unwrap();
    seed.put(1, b"a", b"0").unwrap();
    seed.put(2, b"b", b"0").unwrap();
    seed.commit().unwrap();

    let mut reader = cluster.backend.begin().unwrap();
    reader.capture_read_view().unwrap();
    assert!(reader.read_view_is_current().unwrap());
    assert_eq!(reader.get(1, b"a").unwrap(), Some(b"0".to_vec()));
    let mut writer = cluster.backend.begin().unwrap();
    writer.put(1, b"a", b"1").unwrap();
    writer.put(2, b"b", b"1").unwrap();
    writer.put(2, b"phantom", b"present").unwrap();
    writer.commit().unwrap();
    assert!(!reader.read_view_is_current().unwrap());
    reader.capture_read_view().unwrap();
    assert_eq!(reader.get(2, b"b").unwrap(), Some(b"0".to_vec()));
    assert_eq!(reader.get(2, b"phantom").unwrap(), None);
    let rows = reader
        .scan(2, Bound::Unbounded, Bound::Unbounded, true, 10)
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(
        (&rows[0].key[..], &rows[0].value[..]),
        (&b"b"[..], &b"0"[..])
    );
    assert!(reader
        .scan(
            2,
            Bound::Included(b"p".to_vec()),
            Bound::Unbounded,
            false,
            1
        )
        .unwrap()
        .is_empty());
    reader.commit().unwrap();
}

#[test]
fn stale_write_upgrade_keeps_the_original_reader_and_never_stages_the_write() {
    let cluster = Cluster::new();
    let mut reader = cluster.backend.begin().unwrap();
    reader.capture_read_view().unwrap();
    assert_eq!(reader.get(1, b"a").unwrap(), None);
    let mut writer = cluster.backend.begin().unwrap();
    writer.put(2, b"unread", b"new").unwrap();
    writer.commit().unwrap();
    assert_eq!(
        reader.put(1, b"attempt", b"private").unwrap_err().kind(),
        ErrorKind::Busy
    );
    assert_eq!(reader.get(2, b"unread").unwrap(), None);
    assert_eq!(reader.get(1, b"attempt").unwrap(), None);
    reader.commit().unwrap();
    let mut fresh = cluster.backend.begin().unwrap();
    assert_eq!(fresh.get(1, b"attempt").unwrap(), None);
    assert_eq!(fresh.get(2, b"unread").unwrap(), Some(b"new".to_vec()));
    fresh.commit().unwrap();
}

#[test]
fn retained_view_writer_commits_its_private_effects_through_normal_two_phase_commit() {
    let cluster = Cluster::new();
    let mut writer = cluster.backend.begin().unwrap();
    writer.capture_read_view().unwrap();
    writer.put(1, b"a", b"one").unwrap();
    writer.put(2, b"b", b"two").unwrap();
    assert_eq!(writer.get(1, b"a").unwrap(), Some(b"one".to_vec()));
    writer.commit().unwrap();
    let mut fresh = cluster.backend.begin().unwrap();
    assert_eq!(fresh.get(1, b"a").unwrap(), Some(b"one".to_vec()));
    assert_eq!(fresh.get(2, b"b").unwrap(), Some(b"two".to_vec()));
    fresh.commit().unwrap();
}

#[test]
fn capture_after_data_access_is_refused_without_refreshing_the_attempt() {
    let cluster = Cluster::new();
    let mut reader = cluster.backend.begin().unwrap();
    reader.get(1, b"absent").unwrap();
    assert_eq!(
        reader.capture_read_view().unwrap_err().kind(),
        ErrorKind::InvalidArgument
    );
    assert!(reader.get(2, b"absent").is_err());
    reader.rollback().unwrap();
}

#[test]
fn idle_retained_view_outlives_the_participant_timeout_with_heartbeats() {
    let cluster = Cluster::new();
    let mut reader = cluster.backend.begin().unwrap();
    reader.capture_read_view().unwrap();
    assert_eq!(reader.get(1, b"absent").unwrap(), None);
    // The real participant service abandons idle unprepared work after 30s.
    // No foreground request is sent during this interval.
    std::thread::sleep(std::time::Duration::from_secs(32));
    let mut writer = cluster.backend.begin().unwrap();
    writer.put(2, b"later", b"new").unwrap();
    writer.commit().unwrap();
    assert_eq!(reader.get(2, b"later").unwrap(), None);
    reader.commit().unwrap();
}

#[test]
#[cfg(feature = "test-hooks")]
fn lost_read_only_commit_reply_resolves_the_saved_commit_without_replaying_reads() {
    let cluster = Cluster::new();
    let mut reader = cluster.backend.begin().unwrap();
    reader.capture_read_view().unwrap();
    assert_eq!(reader.get(1, b"a").unwrap(), None);
    let mut writer = cluster.backend.begin().unwrap();
    writer.put(2, b"b", b"new").unwrap();
    writer.commit().unwrap();
    let id = reader.id();
    mako_kv::runtime::drop_next_commit_reply();
    let error = reader.commit().unwrap_err();
    assert_eq!(error.kind(), ErrorKind::UnknownCommit);
    assert_eq!(error.transaction_id(), Some(id));
    assert_eq!(
        cluster.backend.resolve(id).unwrap(),
        mako_kv::Outcome::Commit
    );
    let mut fresh = cluster.backend.begin().unwrap();
    assert_eq!(fresh.get(2, b"b").unwrap(), Some(b"new".to_vec()));
    fresh.commit().unwrap();
}

#[test]
#[cfg(feature = "test-hooks")]
fn capture_refuses_a_native_partial_install_after_the_first_owner_released_its_locks() {
    let cluster = Cluster::new();
    let mut seed = cluster.backend.begin().unwrap();
    seed.put(1, b"a", b"0").unwrap();
    seed.put(2, b"b", b"0").unwrap();
    seed.commit().unwrap();
    let mut writer = cluster.backend.begin().unwrap();
    writer.put(1, b"a", b"1").unwrap();
    writer.put(2, b"b", b"1").unwrap();
    std::thread::scope(|scope| {
        let pause = mako_runtime::client::completion_pause::arm(writer.id(), 0).unwrap();
        let commit = scope.spawn(move || writer.commit());
        pause.wait(std::time::Duration::from_secs(10)).unwrap();
        // Owner 0 has applied Commit and released its locks; owner 1 still
        // retains its prepared locks and old rows. Capture must publish no view.
        let mut reader = cluster.backend.begin().unwrap();
        assert_eq!(
            reader.capture_read_view().unwrap_err().kind(),
            ErrorKind::Busy
        );
        assert!(reader.get(1, b"a").is_err());
        assert!(reader.get(2, b"b").is_err());
        reader.rollback().unwrap();
        pause.resume();
        commit.join().unwrap().unwrap();
    });
    let mut fresh = cluster.backend.begin().unwrap();
    fresh.capture_read_view().unwrap();
    assert_eq!(fresh.get(1, b"a").unwrap(), Some(b"1".to_vec()));
    assert_eq!(fresh.get(2, b"b").unwrap(), Some(b"1".to_vec()));
    fresh.commit().unwrap();
}

#[test]
fn restarted_participant_cannot_silently_replace_a_lost_snapshot() {
    let mut cluster = Cluster::new();
    let mut seed = cluster.backend.begin().unwrap();
    seed.put(2, b"b", b"old").unwrap();
    seed.commit().unwrap();
    let mut reader = cluster.backend.begin().unwrap();
    reader.capture_read_view().unwrap();
    assert_eq!(reader.get(2, b"b").unwrap(), Some(b"old".to_vec()));
    let reader_id = reader.id();
    cluster.restart_peer();
    assert!(
        reader.get(2, b"b").is_err(),
        "the old participant lease must be lost"
    );
    assert!(
        reader.capture_read_view().is_err(),
        "failed attempts cannot refresh their view"
    );
    // Recovery saves Abort and obtains terminal acknowledgements from every
    // original owner. Restart alone does not authorize lane reuse.
    reader.rollback().unwrap();
    let mut writer = cluster.backend.begin().unwrap();
    assert_eq!(writer.id().worker, reader_id.worker);
    writer.put(2, b"b", b"new").unwrap();
    writer.commit().unwrap();
    let mut fresh = cluster.backend.begin().unwrap();
    fresh.capture_read_view().unwrap();
    assert_eq!(fresh.get(2, b"b").unwrap(), Some(b"new".to_vec()));
    fresh.commit().unwrap();
}

#[cfg(feature = "test-hooks")]
#[test]
fn unavailable_owner_retains_cleanup_pins_until_saved_abort_is_fully_acknowledged() {
    let mut cluster = Cluster::new();
    let epochs = cluster.backend.test_epoch_domain();
    let mut reader = cluster.backend.begin().unwrap();
    reader.capture_read_view().unwrap();
    reader.put(1, b"private", b"local").unwrap();
    reader.put(2, b"private", b"remote").unwrap();
    let id = reader.id();
    let cut = epochs.cut().unwrap();
    assert!(!epochs.drained(cut).unwrap());
    cluster.stop_peer();
    let error = reader.rollback().unwrap_err();
    assert_eq!(error.kind(), ErrorKind::UnknownCommit);
    assert_eq!(error.transaction_id(), Some(id));
    assert!(
        !epochs.drained(cut).unwrap(),
        "unconfirmed cleanup lost its pin"
    );
    assert_eq!(
        cluster.backend.resolve(id).unwrap_err().kind(),
        ErrorKind::UnknownCommit
    );
    assert!(!epochs.drained(cut).unwrap());
    // Reserve the other lanes to prove that this particular lane stays fenced.
    let others: Vec<_> = (0..3).map(|_| cluster.backend.begin().unwrap()).collect();
    assert!(matches!(cluster.backend.begin(), Err(e) if e.kind() == ErrorKind::Busy));
    cluster.restart_peer();
    assert_eq!(
        cluster.backend.resolve(id).unwrap(),
        mako_kv::Outcome::Abort
    );
    assert!(
        epochs.drained(cut).unwrap(),
        "confirmed cleanup leaked its old pin"
    );
    let mut fresh = cluster.backend.begin().unwrap();
    assert_eq!(fresh.id().worker, id.worker);
    fresh.capture_read_view().unwrap();
    assert_eq!(fresh.get(1, b"private").unwrap(), None);
    assert_eq!(fresh.get(2, b"private").unwrap(), None);
    fresh.put(2, b"new", b"survives").unwrap();
    fresh.commit().unwrap();
    assert_eq!(
        cluster.backend.resolve(id).unwrap(),
        mako_kv::Outcome::Abort
    );
    for other in others {
        other.rollback().unwrap();
    }
    let mut check = cluster.backend.begin().unwrap();
    assert_eq!(check.get(2, b"new").unwrap(), Some(b"survives".to_vec()));
    check.commit().unwrap();
}

#[cfg(feature = "test-hooks")]
#[test]
fn commit_before_prepare_recovers_a_lost_participant_without_replaying_writes() {
    let mut cluster = Cluster::new();
    for unavailable in [false, true] {
        let mut tx = cluster.backend.begin().unwrap();
        tx.capture_read_view().unwrap();
        tx.put(1, b"private", b"local").unwrap();
        tx.put(2, b"private", b"remote").unwrap();
        let id = tx.id();
        if unavailable {
            cluster.stop_peer();
        } else {
            cluster.restart_peer();
        }
        let error = tx.commit().unwrap_err();
        if unavailable {
            assert_eq!(error.kind(), ErrorKind::UnknownCommit);
            assert_eq!(error.transaction_id(), Some(id));
            cluster.restart_peer();
        } else {
            assert_eq!(error.kind(), ErrorKind::Busy);
        }
        assert_eq!(
            cluster.backend.resolve(id).unwrap(),
            mako_kv::Outcome::Abort
        );
        let mut fresh = cluster.backend.begin().unwrap();
        assert_eq!(fresh.id().worker, id.worker);
        assert_eq!(fresh.get(1, b"private").unwrap(), None);
        assert_eq!(fresh.get(2, b"private").unwrap(), None);
        fresh.commit().unwrap();
    }
}

#[cfg(feature = "test-hooks")]
#[test]
fn lost_registration_reply_cancels_the_original_descriptor_without_prepare() {
    let cluster = Cluster::new();
    let mut tx = cluster.backend.begin().unwrap();
    tx.capture_read_view().unwrap();
    tx.put(1, b"private", b"local").unwrap();
    tx.put(2, b"private", b"remote").unwrap();
    let id = tx.id();
    let _fault = mako_runtime::client::registration_reply::lose_once(id).unwrap();
    assert_eq!(tx.commit().unwrap_err().kind(), ErrorKind::Busy);
    assert_eq!(
        cluster.backend.resolve(id).unwrap(),
        mako_kv::Outcome::Abort
    );
    let mut fresh = cluster.backend.begin().unwrap();
    assert_eq!(fresh.id().worker, id.worker);
    assert_eq!(fresh.get(1, b"private").unwrap(), None);
    assert_eq!(fresh.get(2, b"private").unwrap(), None);
    fresh.commit().unwrap();
}

#[cfg(feature = "test-hooks")]
#[test]
fn abandoned_view_reclaims_its_pin_and_slot_after_owner_returns_without_manual_resolution() {
    use std::time::{Duration, Instant};
    let mut cluster = Cluster::new();
    let epochs = cluster.backend.test_epoch_domain();
    let mut tx = cluster.backend.begin().unwrap();
    tx.capture_read_view().unwrap();
    tx.put(1, b"abandoned", b"local").unwrap();
    tx.put(2, b"abandoned", b"remote").unwrap();
    let id = tx.id();
    let cut = epochs.cut().unwrap();
    cluster.stop_peer();
    drop(tx);
    let others: Vec<_> = (0..3).map(|_| cluster.backend.begin().unwrap()).collect();
    std::thread::sleep(Duration::from_millis(1200));
    assert!(!epochs.drained(cut).unwrap());
    assert!(matches!(cluster.backend.begin(), Err(e) if e.kind() == ErrorKind::Busy));
    cluster.restart_peer();
    let deadline = Instant::now() + Duration::from_secs(15);
    while !epochs.drained(cut).unwrap() {
        assert!(
            Instant::now() < deadline,
            "abandoned snapshot was never reclaimed"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    let mut fresh = loop {
        match cluster.backend.begin() {
            Ok(tx) => break tx,
            Err(error) if error.kind() == ErrorKind::Busy && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(error) => panic!("abandoned lane was never reclaimed: {error}"),
        }
    };
    assert_eq!(fresh.id().worker, id.worker);
    fresh.capture_read_view().unwrap();
    assert_eq!(fresh.get(1, b"abandoned").unwrap(), None);
    assert_eq!(fresh.get(2, b"abandoned").unwrap(), None);
    fresh.commit().unwrap();
    for other in others {
        other.rollback().unwrap();
    }
}

#[cfg(feature = "test-hooks")]
#[test]
fn automatic_cleanup_waits_for_the_terminal_owner_and_preserves_later_writes() {
    use std::time::{Duration, Instant};
    let cluster = Cluster::new();
    let mut tx = cluster.backend.begin().unwrap();
    tx.capture_read_view().unwrap();
    tx.put(1, b"saved", b"old").unwrap();
    tx.put(2, b"saved", b"old").unwrap();
    let id = tx.id();
    let pause = mako_kv::runtime::finishing_pause::arm(id).unwrap();
    mako_kv::runtime::drop_next_commit_reply();
    let commit = std::thread::spawn(move || tx.commit());
    pause.wait_reached();
    let others: Vec<_> = (0..3).map(|_| cluster.backend.begin().unwrap()).collect();
    // The commit is saved, but its owner has not returned. Background cleanup
    // must not release its slot before NativeSession receives owner cleanup.
    std::thread::sleep(Duration::from_millis(2200));
    assert!(matches!(cluster.backend.begin(), Err(e) if e.kind() == ErrorKind::Busy));
    let mut others = others.into_iter();
    let mut writer = others.next().unwrap();
    writer.put(1, b"saved", b"new").unwrap();
    writer.put(2, b"saved", b"new").unwrap();
    writer.commit().unwrap();
    // Reserve that newly freed slot so only the old uncertain slot can return.
    let occupied = cluster.backend.begin().unwrap();
    drop(pause);
    let error = commit.join().unwrap().unwrap_err();
    assert_eq!(error.kind(), ErrorKind::UnknownCommit);
    assert_eq!(error.transaction_id(), Some(id));
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut fresh = loop {
        match cluster.backend.begin() {
            Ok(tx) => break tx,
            Err(error) if error.kind() == ErrorKind::Busy && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(error) => panic!("saved completion was never reclaimed: {error}"),
        }
    };
    assert_eq!(fresh.id().worker, id.worker);
    assert_eq!(fresh.get(1, b"saved").unwrap(), Some(b"new".to_vec()));
    assert_eq!(fresh.get(2, b"saved").unwrap(), Some(b"new".to_vec()));
    fresh.commit().unwrap();
    occupied.rollback().unwrap();
    for other in others {
        other.rollback().unwrap();
    }
}

#[test]
fn staged_statement_rollback_keeps_earlier_cross_shard_writes() {
    use mako_kv::staged::{Limits, StagedSession};
    let cluster = Cluster::new();
    let mut seed = cluster.backend.begin().unwrap();
    seed.put(1, b"row", b"old").unwrap();
    seed.put(2, b"index", b"old index").unwrap();
    seed.commit().unwrap();
    let mut session = StagedSession::begin(&cluster.backend, Limits::default()).unwrap();
    session.put(1, b"row", b"earlier").unwrap();
    let statement = session.savepoint().unwrap();
    session.delete(1, b"row").unwrap();
    session.put(2, b"index", b"discard").unwrap();
    let nested = session.savepoint().unwrap();
    session.put(1, b"new", b"discard").unwrap();
    session.release(nested).unwrap();
    session.rollback_to(statement).unwrap();
    assert_eq!(session.get(1, b"row").unwrap(), Some(b"earlier".to_vec()));
    assert_eq!(session.get(1, b"new").unwrap(), None);
    assert_eq!(
        session.get(2, b"index").unwrap(),
        Some(b"old index".to_vec())
    );
    session.put(2, b"index", b"earlier index").unwrap();
    session.release(statement).unwrap();
    session.commit().unwrap();
    let mut fresh = cluster.backend.begin().unwrap();
    assert_eq!(fresh.get(1, b"row").unwrap(), Some(b"earlier".to_vec()));
    assert_eq!(fresh.get(1, b"new").unwrap(), None);
    assert_eq!(
        fresh.get(2, b"index").unwrap(),
        Some(b"earlier index".to_vec())
    );
    fresh.commit().unwrap();
}

#[test]
fn staged_rolled_back_writes_complete_against_the_original_snapshot() {
    use mako_kv::staged::{Limits, StagedSession};
    let cluster = Cluster::new();
    let mut session = StagedSession::begin(&cluster.backend, Limits::default()).unwrap();
    let mark = session.savepoint().unwrap();
    session.put(1, b"a", b"private").unwrap();
    session.put(2, b"b", b"private").unwrap();
    let mut writer = cluster.backend.begin().unwrap();
    writer.put(1, b"a", b"new").unwrap();
    writer.put(2, b"b", b"new").unwrap();
    writer.commit().unwrap();
    session.rollback_to(mark).unwrap();
    assert_eq!(session.get(1, b"a").unwrap(), None);
    assert!(session
        .scan(2, Bound::Unbounded, Bound::Unbounded, false, 1)
        .unwrap()
        .is_empty());
    session.commit().unwrap();
    let mut fresh = cluster.backend.begin().unwrap();
    assert_eq!(fresh.get(1, b"a").unwrap(), Some(b"new".to_vec()));
    assert_eq!(fresh.get(2, b"b").unwrap(), Some(b"new".to_vec()));
    fresh.commit().unwrap();
}

#[test]
#[cfg(feature = "test-hooks")]
fn staged_unknown_commit_reply_resolves_the_original_effects_once() {
    use mako_kv::staged::{Limits, StagedSession};
    let cluster = Cluster::new();
    let mut session = StagedSession::begin(&cluster.backend, Limits::default()).unwrap();
    session.put(1, b"row", b"committed").unwrap();
    session.put(2, b"index", b"committed").unwrap();
    let mark = session.savepoint().unwrap();
    session.put(2, b"index", b"discard").unwrap();
    session.rollback_to(mark).unwrap();
    let id = session.id();
    mako_kv::runtime::drop_next_commit_reply();
    let error = session.commit().unwrap_err();
    assert_eq!(error.kind(), ErrorKind::UnknownCommit);
    assert_eq!(error.transaction_id(), Some(id));
    assert_eq!(
        cluster.backend.resolve(id).unwrap(),
        mako_kv::Outcome::Commit
    );
    let mut fresh = cluster.backend.begin().unwrap();
    assert_eq!(fresh.get(1, b"row").unwrap(), Some(b"committed".to_vec()));
    assert_eq!(fresh.get(2, b"index").unwrap(), Some(b"committed".to_vec()));
    fresh.commit().unwrap();
}

#[test]
fn busy_retained_reader_keeps_unread_participants_alive() {
    use std::time::{Duration, Instant};
    let cluster = Cluster::new();
    let mut reader = cluster.backend.begin().unwrap();
    reader.capture_read_view().unwrap();
    let deadline = Instant::now() + Duration::from_secs(32);
    let mut previous = Instant::now();
    while Instant::now() < deadline {
        // Continuous foreground work must not depend on the command lane ever
        // reaching its five-second idle timeout. Owner 1 stays unread here.
        assert!(
            previous.elapsed() < Duration::from_secs(4),
            "fixture was not continuously active"
        );
        reader.get(1, b"active").unwrap();
        previous = Instant::now();
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(reader.get(2, b"unread").unwrap(), None);
    reader.commit().unwrap();
}

#[test]
fn retained_scans_cover_engine_maximum_keys_across_wire_pages() {
    let cluster = Cluster::new();
    // The protocol's 1 MiB key limit applies to RocksDB. Optional Masstree
    // retains its native 1 KiB limit. Both fixtures must cross wire pages;
    // larger keys also exercise the expanded request bounds and continuation.
    let masstree = matches!(
        cluster.reopen_config().engine,
        mako_runtime::node::EngineConfig::RocksDb { masstree: true, .. }
    );
    let (key_bytes, count) = if masstree {
        (1024, 70)
    } else {
        (sto_core::limits::MAX_KEY, 20)
    };
    let keys: Vec<_> = (0..count)
        .map(|suffix| {
            let mut key = vec![b'a'; key_bytes];
            *key.last_mut().unwrap() = suffix;
            key
        })
        .collect();
    // Seed below the unchanged 32 MiB encoded transaction budget. A complete
    // scan also stays below its collection budget, even for 1 MiB keys.
    for batch in keys.chunks(8) {
        let mut seed = cluster.backend.begin().unwrap();
        for key in batch {
            seed.put(1, key, b"value").unwrap();
        }
        seed.commit().unwrap();
    }
    let mut reader = cluster.backend.begin().unwrap();
    reader.capture_read_view().unwrap();
    let forward = reader
        .scan(
            1,
            Bound::Included(keys[0].clone()),
            Bound::Included(keys[keys.len() - 1].clone()),
            false,
            100,
        )
        .unwrap();
    assert_eq!(forward.into_iter().map(|r| r.key).collect::<Vec<_>>(), keys);
    let reverse = reader
        .scan(
            1,
            Bound::Included(keys[0].clone()),
            Bound::Included(keys[keys.len() - 1].clone()),
            true,
            100,
        )
        .unwrap();
    assert_eq!(
        reverse.into_iter().map(|r| r.key).collect::<Vec<_>>(),
        keys.iter().rev().cloned().collect::<Vec<_>>()
    );
    let tail = reader
        .scan(
            1,
            Bound::Excluded(keys[keys.len() - 2].clone()),
            Bound::Included(keys[keys.len() - 1].clone()),
            false,
            2,
        )
        .unwrap();
    assert_eq!(
        tail.into_iter().map(|r| r.key).collect::<Vec<_>>(),
        vec![keys[keys.len() - 1].clone()]
    );
    reader.commit().unwrap();
}

#[test]
fn staged_cursor_pages_read_more_than_the_collection_budget_without_truncation() {
    use mako_kv::staged::{Limits, PageLimits, StagedSession};
    let cluster = Cluster::new();
    let size = 12 * 1024 * 1024;
    for key in *b"abc" {
        let mut seed = cluster.backend.begin().unwrap();
        seed.put(2, &[key], &vec![key; size]).unwrap();
        seed.commit().unwrap();
    }
    let mut reader = StagedSession::begin(&cluster.backend, Limits::default()).unwrap();
    for reverse in [false, true] {
        let error = reader
            .scan(2, Bound::Unbounded, Bound::Unbounded, reverse, 3)
            .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Incomplete);
        assert_eq!(reader.get(2, b"a").unwrap().unwrap().len(), size);
        let mut cursor = reader
            .cursor(2, Bound::Unbounded, Bound::Unbounded, reverse)
            .unwrap();
        let expected = if reverse { *b"cba" } else { *b"abc" };
        for (index, key) in expected.into_iter().enumerate() {
            let page = reader
                .page(
                    &mut cursor,
                    PageLimits {
                        rows: 10,
                        bytes: 13 * 1024 * 1024,
                    },
                )
                .unwrap();
            assert_eq!(page.done, index == 2);
            assert_eq!(page.rows.len(), 1);
            assert_eq!(page.rows[0].key, [key]);
            assert_eq!(page.rows[0].value.len(), size);
            assert!(page.rows[0].value.iter().all(|byte| *byte == key));
        }
    }
    reader.commit().unwrap();
}

fn queued_result<T>(mut ticket: mako_kv::queued::Ticket<T>) -> mako_kv::Result<T> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        if let std::task::Poll::Ready(result) = ticket.try_poll() {
            return result;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "native queued operation deadline"
        );
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

#[test]
fn queued_commands_preserve_savepoints_and_cursor_ownership_across_shards() {
    use mako_kv::queued::QueuedSession;
    let cluster = Cluster::new();
    let backend = std::sync::Arc::new(cluster.backend);
    let (mut queue, started) = QueuedSession::begin(backend.clone(), Default::default()).unwrap();
    assert_eq!(
        Some(queued_result(started).unwrap()),
        queue.transaction_id()
    );
    queued_result(queue.put(1, b"row".to_vec(), b"earlier".to_vec()).unwrap()).unwrap();
    let mark = queued_result(queue.savepoint().unwrap()).unwrap();
    queued_result(
        queue
            .put(2, b"index".to_vec(), b"discard".to_vec())
            .unwrap(),
    )
    .unwrap();
    queued_result(queue.delete(1, b"row".to_vec()).unwrap()).unwrap();
    queued_result(queue.rollback_to(mark).unwrap()).unwrap();
    queued_result(queue.release(mark).unwrap()).unwrap();
    let mut cursor = Some(
        queued_result(
            queue
                .cursor(1, Bound::Unbounded, Bound::Unbounded, false)
                .unwrap(),
        )
        .unwrap(),
    );
    let pending = queue.page(&mut cursor, Default::default()).unwrap();
    assert!(cursor.is_none());
    let (_, page) = queued_result(pending).unwrap();
    let page = page.unwrap();
    assert!(page.done);
    assert_eq!(page.rows.len(), 1);
    assert_eq!(page.rows[0].value, b"earlier");
    queued_result(queue.commit().unwrap()).unwrap();
    let mut fresh = backend.begin().unwrap();
    assert_eq!(fresh.get(1, b"row").unwrap(), Some(b"earlier".to_vec()));
    assert_eq!(fresh.get(2, b"index").unwrap(), None);
    fresh.commit().unwrap();
}

#[test]
fn dropped_queued_owner_aborts_accepted_private_effects_and_releases_its_lane() {
    use mako_kv::queued::QueuedSession;
    let cluster = Cluster::new();
    let backend = std::sync::Arc::new(cluster.backend);
    let (mut queue, started) = QueuedSession::begin(backend.clone(), Default::default()).unwrap();
    queued_result(started).unwrap();
    queued_result(queue.put(1, b"row".to_vec(), b"private".to_vec()).unwrap()).unwrap();
    drop(
        queue
            .put(2, b"index".to_vec(), b"private".to_vec())
            .unwrap(),
    );
    drop(queue);
    let mut fresh = backend.begin().unwrap();
    assert_eq!(fresh.get(1, b"row").unwrap(), None);
    assert_eq!(fresh.get(2, b"index").unwrap(), None);
    fresh.put(2, b"new".as_slice(), b"committed").unwrap();
    fresh.commit().unwrap();
}

#[test]
#[cfg(feature = "test-hooks")]
fn queued_lost_commit_reply_resolves_without_overwriting_later_writes() {
    use mako_kv::queued::QueuedSession;
    let cluster = Cluster::new();
    let backend = std::sync::Arc::new(cluster.backend);
    let (mut queue, started) = QueuedSession::begin(backend.clone(), Default::default()).unwrap();
    let id = queued_result(started).unwrap();
    queued_result(queue.put(1, b"row".to_vec(), b"one".to_vec()).unwrap()).unwrap();
    queued_result(queue.put(2, b"index".to_vec(), b"one".to_vec()).unwrap()).unwrap();
    mako_kv::runtime::drop_next_commit_reply();
    let error = queued_result(queue.commit().unwrap()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::UnknownCommit);
    assert_eq!(error.transaction_id(), Some(id));
    assert!(queue.rollback().is_err());
    let mut later = backend.begin().unwrap();
    later.put(1, b"row", b"two").unwrap();
    later.put(2, b"index", b"two").unwrap();
    later.commit().unwrap();
    // Background cleanup can own the original lane while resolve observes it.
    // Busy is retryable; every retry must still name the original transaction.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        assert_eq!(queue.transaction_id(), Some(id));
        match queue.resolve() {
            Ok(outcome) => {
                assert_eq!(outcome, mako_kv::Outcome::Commit);
                break;
            }
            Err(error) if error.kind() == ErrorKind::Busy => {
                assert!(std::time::Instant::now() < deadline, "resolution stayed Busy: {error}");
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            Err(error) => panic!("original queued commit did not resolve: {error}"),
        }
    }
    let mut fresh = backend.begin().unwrap();
    assert_eq!(fresh.get(1, b"row").unwrap(), Some(b"two".to_vec()));
    assert_eq!(fresh.get(2, b"index").unwrap(), Some(b"two".to_vec()));
    fresh.commit().unwrap();
}

#[test]
fn completed_readers_open_equivalent_successors_with_new_marks_and_cursors() {
    use mako_kv::staged::{Limits, PageLimits, StagedSession};
    let cluster = Cluster::new();
    for mode in 0..5 {
        let mut seed = cluster.backend.begin().unwrap();
        seed.put(1, b"a", b"old-a").unwrap();
        seed.put(2, b"b", b"old-b").unwrap();
        seed.commit().unwrap();
        let mut source = StagedSession::begin(&cluster.backend, Limits::default()).unwrap();
        let old_mark = source.savepoint().unwrap();
        let mut old_cursor = source
            .cursor(1, Bound::Unbounded, Bound::Unbounded, false)
            .unwrap();
        if mode < 3 {
            source.put(1, b"a", b"own-a").unwrap();
            if mode != 2 {
                source.put(2, b"b", b"own-b").unwrap();
            }
        } else if mode == 4 {
            source.put(1, b"a", b"discard").unwrap();
            source.rollback_to(old_mark).unwrap();
        }
        // Missing deletes are KV successes but publish no physical row version.
        source.delete(2, b"absent").unwrap();
        let old_id = source.id();
        let completion = if mode == 1 {
            source.rollback_retaining()
        } else {
            source.commit_retaining()
        };
        completion.result.unwrap();
        let mut reader = completion.reader.unwrap();
        let before_a = reader.get(1, b"a").unwrap();
        let before_b = reader.get(2, b"b").unwrap();
        let mut next = reader.begin_successor().unwrap();
        assert_ne!(next.id(), old_id);
        assert_eq!(next.id().worker, old_id.worker);
        assert_eq!(next.get(1, b"a").unwrap(), before_a);
        assert_eq!(next.get(2, b"b").unwrap(), before_b);
        assert_eq!(
            next.rollback_to(old_mark).unwrap_err().kind(),
            ErrorKind::InvalidArgument
        );
        assert_eq!(
            next.page(&mut old_cursor, PageLimits::default())
                .err()
                .unwrap()
                .kind(),
            ErrorKind::InvalidArgument
        );
        let mark = next.savepoint().unwrap();
        next.put(1, b"a", b"discard-again").unwrap();
        next.rollback_to(mark).unwrap();
        assert_eq!(next.get(1, b"a").unwrap(), before_a);
        next.put(1, b"a", b"next-a").unwrap();
        next.put(2, b"b", b"next-b").unwrap();
        let completion = next.commit_retaining();
        completion.result.unwrap();
        let mut next_reader = completion.reader.unwrap();
        let mut third = next_reader.begin_successor().unwrap();
        assert_eq!(third.get(1, b"a").unwrap().unwrap(), b"next-a");
        assert_eq!(third.get(2, b"b").unwrap().unwrap(), b"next-b");
        third.rollback().unwrap();
        assert_eq!(reader.get(1, b"a").unwrap(), before_a);
        assert_eq!(reader.get(2, b"b").unwrap(), before_b);
        assert_eq!(
            reader.begin_successor().err().unwrap().kind(),
            ErrorKind::Busy
        );
    }
}

#[test]
fn completed_reader_refuses_foreign_point_range_and_aba_publications() {
    use mako_kv::staged::{Limits, StagedSession};
    let cluster = Cluster::new();
    for owner in [1, 2] {
        for change in 0..3 {
            let mut seed = cluster.backend.begin().unwrap();
            seed.put(owner, b"a", b"old").unwrap();
            seed.delete(owner, b"new").unwrap();
            seed.commit().unwrap();
            let mut source = StagedSession::begin(&cluster.backend, Limits::default()).unwrap();
            source.put(1, b"own", b"own-value").unwrap();
            let completion = source.commit_retaining();
            completion.result.unwrap();
            let mut reader = completion.reader.unwrap();
            let mut foreign = cluster.backend.begin().unwrap();
            foreign
                .put(owner, if change == 1 { b"new" } else { b"a" }, b"foreign")
                .unwrap();
            foreign.commit().unwrap();
            if change == 2 {
                let mut restore = cluster.backend.begin().unwrap();
                restore.put(owner, b"a", b"old").unwrap();
                restore.commit().unwrap();
            }
            let error = reader.begin_successor().err().expect("changed snapshot");
            assert_eq!(error.kind(), ErrorKind::Busy);
            assert_eq!(error.transaction_id(), Some(reader.id()));
            assert_eq!(reader.get(owner, b"a").unwrap().unwrap(), b"old");
            assert_eq!(reader.get(owner, b"new").unwrap(), None);
            assert_eq!(reader.get(1, b"own").unwrap().unwrap(), b"own-value");
        }
    }
}

#[test]
fn independently_admitted_successors_preserve_occ_without_reserving_one_writer() {
    use mako_kv::staged::{Limits, StagedSession};
    let cluster = Cluster::new();
    let completion = StagedSession::begin(&cluster.backend, Limits::default())
        .unwrap()
        .commit_retaining();
    completion.result.unwrap();
    let mut reader = completion.reader.unwrap();
    let mut left = reader.begin_successor().unwrap();
    let mut right = reader.begin_successor().unwrap();
    for owner in [1, 2] {
        left.put(owner, b"left", b"left").unwrap();
        right.put(owner, b"right", b"right").unwrap();
    }
    left.commit().unwrap();
    right.commit().unwrap();
    assert_eq!(reader.get(1, b"left").unwrap(), None);
    let completion = StagedSession::begin(&cluster.backend, Limits::default())
        .unwrap()
        .commit_retaining();
    completion.result.unwrap();
    let mut reader = completion.reader.unwrap();
    let mut dependent = reader.begin_successor().unwrap();
    let mut other = reader.begin_successor().unwrap();
    assert_eq!(dependent.get(1, b"left").unwrap().unwrap(), b"left");
    dependent.put(2, b"dependent", b"must abort").unwrap();
    other.put(1, b"left", b"changed").unwrap();
    other.commit().unwrap();
    assert_eq!(dependent.commit().unwrap_err().kind(), ErrorKind::Busy);
    let mut check = cluster.backend.begin().unwrap();
    assert_eq!(check.get(2, b"dependent").unwrap(), None);
    check.commit().unwrap();
}

#[path = "support/connection_exclusion.rs"]
mod connection_exclusion;

#[test]
fn certified_scan_pages_keep_the_original_view_after_a_peer_write() {
    let cluster = Cluster::new();
    let mut seed = cluster.backend.begin().unwrap();
    for key in 0..130u8 {
        seed.put(1, &[key], &[key]).unwrap();
    }
    seed.commit().unwrap();
    let mut reader = cluster.backend.begin().unwrap();
    assert_eq!(
        reader
            .scan_captured_page(1, Bound::Unbounded, Bound::Unbounded, false)
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidArgument
    );
    reader.capture_read_view().unwrap();
    let first = reader
        .scan_captured_page(1, Bound::Unbounded, Bound::Unbounded, false)
        .unwrap();
    assert_eq!(first.len(), 64);
    assert_eq!(first.last().unwrap().key, [63]);
    let mut writer = cluster.backend.begin().unwrap();
    writer.delete(1, &[64]).unwrap();
    writer.put(1, &[65], b"new").unwrap();
    writer.put(1, &[200], b"later").unwrap();
    writer.commit().unwrap();
    let mut last = vec![63];
    let mut keys = Vec::new();
    loop {
        let page = reader
            .scan_captured_page(1, Bound::Excluded(last), Bound::Unbounded, false)
            .unwrap();
        if page.is_empty() {
            break;
        }
        assert!(page.len() <= 64);
        last = page.last().unwrap().key.clone();
        for row in page {
            assert_eq!(row.key, row.value);
            keys.push(row.key[0]);
        }
    }
    assert_eq!(keys, (64..130u8).collect::<Vec<_>>());
    let reverse = reader
        .scan_captured_page(1, Bound::Unbounded, Bound::Unbounded, true)
        .unwrap();
    assert_eq!(reverse.len(), 64);
    assert_eq!(reverse.first().unwrap().key, [129]);
    assert_eq!(reverse.last().unwrap().key, [66]);
    reader.commit().unwrap();
}

#[path = "support/checkpoint.rs"]
mod checkpoint;
