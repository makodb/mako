//! Characterize the existing OCC API before qualifying SQL-visible reads.
//! Each history has explicit operation order, without timed writer races.
use mako_kv::{Backend, Bound, ErrorKind};

mod support;
use support::Cluster;

#[test]
fn child_node() {
    support::child_node();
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
fn legacy_local_scan_pages_keep_the_snapshot_but_commit_still_certifies_it() {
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
    assert_eq!(reader.commit().unwrap_err().kind(), ErrorKind::Busy);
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
