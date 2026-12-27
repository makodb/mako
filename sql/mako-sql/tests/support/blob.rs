//! Incremental byte access through the public SQL connection and Mako storage.
use super::*;
use mako_sql::JournalPolicy;
use turso_core::LimboError;

fn seed(conn: &Connection) {
    conn.execute("CREATE TABLE t(id INTEGER PRIMARY KEY,v,n); INSERT INTO t VALUES(1,x'01020304',9),(2,x'05060708',10)").unwrap();
}
fn bytes(blob: &mut turso_core::Blob) -> [u8; 4] {
    let mut value = [99; 4];
    blob.read(0, &mut value).unwrap();
    value
}

#[test]
fn sql_blob_writes_keep_raw_text_and_other_columns() {
    let db = database();
    let conn = db.connect().unwrap();
    seed(&conn);
    conn.execute("UPDATE t SET v='abcd' WHERE id=1").unwrap();
    let mut blob = conn.blob_open("t", "v", 1, true).unwrap();
    blob.write(1, &[0xff, 0]).unwrap();
    assert_eq!(bytes(&mut blob), [b'a', 0xff, 0, b'd']);
    blob.close().unwrap();
    let reopened = db.connect().unwrap();
    let mut durable = reopened.blob_open("t", "v", 1, false).unwrap();
    assert_eq!(bytes(&mut durable), [b'a', 0xff, 0, b'd']);
    durable.close().unwrap();

    assert_eq!(
        query(
            &db.connect().unwrap(),
            "SELECT typeof(v),hex(v),n FROM t ORDER BY id"
        ),
        vec![
            vec![json!("text"), json!("61FF0064"), json!(9)],
            vec![json!("blob"), json!("05060708"), json!(10)]
        ]
    );
}

#[test]
fn sql_blob_expiry_is_row_specific_and_identical_updates_expire() {
    let db = database();
    let conn = db.connect().unwrap();
    seed(&conn);
    let mut first = conn.blob_open("t", "v", 1, true).unwrap();
    let mut second = conn.blob_open("t", "v", 1, true).unwrap();
    first.write(0, &[42]).unwrap();
    assert_eq!(bytes(&mut second), [42, 2, 3, 4]);
    conn.execute("UPDATE t SET n=n+1 WHERE id=2").unwrap();
    assert_eq!(bytes(&mut first), [42, 2, 3, 4]);
    conn.execute("UPDATE t SET v=v WHERE id=1").unwrap();
    for blob in [&mut first, &mut second] {
        assert!(matches!(
            blob.read(0, &mut [0; 4]),
            Err(LimboError::BlobHandleExpired)
        ));
        assert_eq!(blob.bytes(), 0);
    }
    first.close().unwrap();
    second.close().unwrap();
    assert_eq!(
        query(&db.connect().unwrap(), "SELECT hex(v),n FROM t ORDER BY id"),
        vec![
            vec![json!("2A020304"), json!(9)],
            vec![json!("05060708"), json!(11)]
        ]
    );
}

#[test]
fn sql_blob_reader_keeps_its_view_when_an_attached_alias_writes() {
    let (db, _, _) = catalog_handles::fixture(JournalPolicy::Wal);
    let conn = db.connect().unwrap();
    seed(&conn);
    conn.execute("ATTACH 'self' AS aux").unwrap();
    let mut blob = conn.blob_open("t", "v", 1, false).unwrap();
    conn.execute("UPDATE aux.t SET v=x'090A0B0C' WHERE id=1")
        .unwrap();
    assert_eq!(bytes(&mut blob), [1, 2, 3, 4]);
    blob.close().unwrap();
    assert_eq!(
        query(&db.connect().unwrap(), "SELECT hex(v) FROM t WHERE id=1"),
        vec![vec![json!("090A0B0C")]]
    );
}

#[test]
fn sql_blob_writer_excludes_a_second_alias_writer() {
    let (db, _, _) = catalog_handles::fixture(JournalPolicy::Wal);
    let conn = db.connect().unwrap();
    seed(&conn);
    conn.execute("ATTACH 'self' AS aux").unwrap();
    let mut blob = conn.blob_open("t", "v", 1, true).unwrap();
    assert_eq!(
        conn.execute("UPDATE aux.t SET v=x'090A0B0C' WHERE id=1")
            .unwrap_err()
            .sqlite_result_code(),
        5
    );
    assert_eq!(bytes(&mut blob), [1, 2, 3, 4]);
    blob.close().unwrap();
}

#[test]
fn sql_blob_rollback_close_does_not_commit_successor_work() {
    let db = database();
    let conn = db.connect().unwrap();
    seed(&conn);
    conn.execute("BEGIN").unwrap();
    let mut old = conn.blob_open("t", "v", 1, true).unwrap();
    old.write(0, &[42]).unwrap();
    conn.execute("ROLLBACK; BEGIN; UPDATE t SET n=77 WHERE id=2")
        .unwrap();
    assert_eq!(
        old.read(0, &mut [0; 4])
            .unwrap_err()
            .sqlite_extended_result_code(),
        516
    );
    assert_eq!(old.close().unwrap_err().sqlite_extended_result_code(), 516);
    assert!(!conn.get_auto_commit());
    assert_eq!(
        query(&db.connect().unwrap(), "SELECT n FROM t WHERE id=2"),
        vec![vec![json!(10)]]
    );
    conn.execute("ROLLBACK").unwrap();
    assert_eq!(
        query(&db.connect().unwrap(), "SELECT hex(v),n FROM t ORDER BY id"),
        vec![
            vec![json!("01020304"), json!(9)],
            vec![json!("05060708"), json!(10)]
        ]
    );
}

#[test]
fn sql_blob_unknown_close_keeps_commit_identity_and_fences_reuse() {
    let db = database();
    let conn = db.connect().unwrap();
    seed(&conn);
    let mut blob = conn.blob_open("t", "v", 1, true).unwrap();
    blob.write(0, &[42]).unwrap();
    mako_kv::runtime::drop_next_commit_reply();
    assert!(blob.close().is_err());
    let error = conn.last_storage_error().unwrap();
    assert_eq!(error.kind(), mako_kv::ErrorKind::UnknownCommit);
    let id = error.transaction_id().unwrap();
    assert!(conn.blob_open("t", "v", 1, false).is_err());
    assert_eq!(db.resolve(id).unwrap(), Outcome::Commit);
    assert!(conn.blob_open("t", "v", 1, true).is_err());
    assert_eq!(
        conn.last_storage_error().unwrap().transaction_id(),
        Some(id)
    );
    assert_eq!(
        query(&db.connect().unwrap(), "SELECT hex(v) FROM t WHERE id=1"),
        vec![vec![json!("2A020304")]]
    );
}

#[test]
fn sql_blob_reopen_keeps_private_writes_until_close() {
    let db = database();
    let conn = db.connect().unwrap();
    seed(&conn);
    conn.execute("UPDATE t SET v=x'0506' WHERE id=2").unwrap();
    let mut blob = conn.blob_open("t", "v", 1, true).unwrap();
    blob.write(0, &[42]).unwrap();
    blob.reopen(2).unwrap();
    assert_eq!(blob.bytes(), 2);
    blob.write(1, &[43]).unwrap();
    blob.reopen(1).unwrap();
    assert_eq!(bytes(&mut blob), [42, 2, 3, 4]);
    assert_eq!(
        query(&db.connect().unwrap(), "SELECT hex(v) FROM t ORDER BY id"),
        vec![vec![json!("01020304")], vec![json!("0506")]]
    );
    blob.close().unwrap();
    assert_eq!(
        query(&db.connect().unwrap(), "SELECT hex(v) FROM t ORDER BY id"),
        vec![vec![json!("2A020304")], vec![json!("052B")]]
    );
}

#[test]
fn sql_blob_reopen_replaces_the_expiry_pin() {
    let db = database();
    let conn = db.connect().unwrap();
    seed(&conn);
    let mut blob = conn.blob_open("t", "v", 1, true).unwrap();
    conn.execute("UPDATE t SET v=v WHERE id=1").unwrap();
    blob.reopen(2).unwrap();
    for _ in 0..64 {
        blob.reopen(1).unwrap();
        blob.reopen(2).unwrap();
    }
    conn.execute("UPDATE t SET v=v WHERE id=1").unwrap();
    assert_eq!(bytes(&mut blob), [5, 6, 7, 8]);
    conn.execute("UPDATE t SET v=v WHERE id=2").unwrap();
    assert!(matches!(
        blob.read(0, &mut [0]),
        Err(LimboError::BlobHandleExpired)
    ));
    assert!(matches!(blob.reopen(1), Err(LimboError::BlobHandleExpired)));
    blob.close().unwrap();
}

#[test]
fn sql_blob_reopen_after_rollback_preserves_successor_work() {
    let db = database();
    let conn = db.connect().unwrap();
    seed(&conn);
    conn.execute("BEGIN").unwrap();
    let mut blob = conn.blob_open("t", "v", 1, true).unwrap();
    blob.write(0, &[42]).unwrap();
    conn.execute("ROLLBACK; BEGIN; UPDATE t SET n=77 WHERE id=2")
        .unwrap();
    assert_eq!(blob.reopen(2).unwrap_err().sqlite_extended_result_code(), 4);
    assert_eq!(blob.bytes(), 0);
    blob.close().unwrap();
    assert!(!conn.get_auto_commit());
    assert_eq!(
        query(&db.connect().unwrap(), "SELECT n FROM t WHERE id=2"),
        vec![vec![json!(10)]]
    );
    assert_eq!(
        query(&conn, "SELECT n FROM t WHERE id=2"),
        vec![vec![json!(77)]]
    );
    conn.execute("COMMIT").unwrap();
    assert_eq!(
        query(&db.connect().unwrap(), "SELECT hex(v),n FROM t ORDER BY id"),
        vec![
            vec![json!("01020304"), json!(9)],
            vec![json!("05060708"), json!(77)]
        ]
    );
}

#[test]
fn sql_blob_failed_reopen_keeps_unknown_commit_identity() {
    let db = database();
    let conn = db.connect().unwrap();
    seed(&conn);
    let mut blob = conn.blob_open("t", "v", 1, true).unwrap();
    blob.write(0, &[42]).unwrap();
    mako_kv::runtime::drop_next_commit_reply();
    assert!(blob.reopen(99).is_err());
    let error = conn.last_storage_error().unwrap();
    assert_eq!(error.kind(), mako_kv::ErrorKind::UnknownCommit);
    let id = error.transaction_id().unwrap();
    assert_eq!(blob.bytes(), 0);
    blob.close().unwrap();
    assert!(conn.blob_open("t", "v", 1, false).is_err());
    assert_eq!(
        conn.last_storage_error().unwrap().transaction_id(),
        Some(id)
    );
    assert_eq!(db.resolve(id).unwrap(), Outcome::Commit);
    assert!(conn.blob_open("t", "v", 1, true).is_err());
    assert_eq!(
        conn.last_storage_error().unwrap().transaction_id(),
        Some(id)
    );
    assert_eq!(
        query(&db.connect().unwrap(), "SELECT hex(v) FROM t WHERE id=1"),
        vec![vec![json!("2A020304")]]
    );
}
