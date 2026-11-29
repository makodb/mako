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
