//! A previously read BLOB must not authorize another access after owner loss.
use super::*;

fn blob_fixture() -> (Arc<Controlled>, Database, Connection, Cursor) {
    let (cluster, db, conn, mut reader) = fixture_on_table(JournalPolicy::Rollback, 2);
    conn.session.rollback(false).unwrap();
    done(conn.session.begin(true).unwrap());
    let record = ImmutableRecord::from_bin_record(vec![2, 20, 1, 2, 3, 4]);
    done(
        reader
            .insert(&BTreeKey::new_table_rowid(1, Some(&record)))
            .unwrap(),
    );
    done(conn.session.commit(true).unwrap());
    assert_eq!(done(reader.blob_column_len(0).unwrap()), 4);
    let mut bytes = turso_core::ValueBlob::new();
    done(reader.blob_read_column(0, 0, 4, &mut bytes).unwrap());
    assert_eq!(bytes.as_slice(), &[1, 2, 3, 4]);
    (cluster, db, conn, reader)
}

#[test]
fn blob_bytes_check_retained_reader_authority_after_restart() {
    let (cluster, _db, conn, mut reader) = blob_fixture();
    cluster.0.lock().unwrap().restart_peer();
    let results = cluster
        .0
        .lock()
        .unwrap()
        .backend
        .test_maintain_readers(std::time::Instant::now() + std::time::Duration::from_secs(10));
    assert!(results.iter().any(|result| result.is_err()));
    let mut state = conn.session.lock_state().unwrap();
    assert!(state.catalog(0).journal.membership.is_none());
    state.healthy().unwrap();
    drop(state);
    let mut bytes = turso_core::ValueBlob::new();
    assert!(reader.blob_read_column(0, 0, 4, &mut bytes).is_err());
    assert!(reader.blob_column_len(0).is_err());
}

#[test]
fn blob_bytes_check_active_authority_with_private_metadata_after_restart() {
    let (cluster, _db, conn, mut reader) = blob_fixture();
    conn.session.rollback(false).unwrap();
    done(conn.session.begin(true).unwrap());
    let mut writer = Cursor::new(
        conn.session.clone(),
        reader.root_page(),
        Tree::Table { columns: 1 },
    );
    put_row(&mut writer, 2, 99);
    let mut bytes = turso_core::ValueBlob::new();
    done(reader.blob_read_column(0, 0, 4, &mut bytes).unwrap());
    assert_eq!(bytes.as_slice(), &[1, 2, 3, 4]);
    cluster.0.lock().unwrap().restart_peer();
    let mut state = conn.session.lock_state().unwrap();
    assert!(state.catalog(0).journal.membership.is_none());
    state.healthy().unwrap();
    drop(state);
    assert!(reader.blob_read_column(0, 0, 4, &mut bytes).is_err());
    assert!(reader.blob_write_column(0, 0, &[42]).is_err());
}
