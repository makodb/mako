use super::*;

#[test]
fn sql_repeated_schema_successors_keep_distinct_objects_and_schema_rollback_trips_old_cursor() {
    let db = database();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE t(id INTEGER PRIMARY KEY); INSERT INTO t VALUES(1),(2); BEGIN")
        .unwrap();
    let mut reader = conn.prepare("SELECT id FROM t ORDER BY id").unwrap();
    assert!(matches!(
        reader.step().unwrap(),
        turso_core::StepResult::Row
    ));
    conn.execute("COMMIT").unwrap();
    for i in 0..3 {
        conn.execute(format!(
            "CREATE TABLE x{i}(v); INSERT INTO x{i} VALUES({i})"
        ))
        .unwrap();
    }
    conn.execute("BEGIN; SAVEPOINT next; CREATE TABLE discarded(v); ROLLBACK TO next")
        .unwrap();
    assert_eq!(
        reader.step().unwrap_err().sqlite_extended_result_code(),
        516
    );
    drop(reader);
    conn.execute("COMMIT").unwrap();
    for i in 0..3 {
        assert_eq!(
            query(&conn, &format!("SELECT v FROM x{i}")),
            vec![vec![json!(i)]]
        );
    }
    assert_eq!(
        query(
            &conn,
            "SELECT count(*) FROM sqlite_schema WHERE name='discarded'"
        ),
        vec![vec![json!(0)]]
    );
    assert_eq!(
        query(&conn, "SELECT id FROM t ORDER BY id"),
        vec![vec![json!(1)], vec![json!(2)]]
    );
}

#[cfg(feature = "test-hooks")]
#[test]
fn sql_unknown_successor_commit_fences_the_connection_and_resolves_only_its_saved_effects() {
    let db = database();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE t(id INTEGER PRIMARY KEY,v); INSERT INTO t VALUES(1,10),(2,20); BEGIN; UPDATE t SET v=11 WHERE id=1").unwrap();
    let mut reader = conn.prepare("SELECT id,v FROM t ORDER BY id").unwrap();
    assert!(matches!(
        reader.step().unwrap(),
        turso_core::StepResult::Row
    ));
    conn.execute("COMMIT; BEGIN; UPDATE t SET v=21 WHERE id=2")
        .unwrap();
    mako_kv::runtime::drop_next_commit_reply();
    assert!(conn.execute("COMMIT").is_err());
    let error = conn.last_storage_error().unwrap();
    assert_eq!(error.kind(), mako_kv::ErrorKind::UnknownCommit);
    let id = error.transaction_id().unwrap();
    assert_eq!(db.resolve(id).unwrap(), Outcome::Commit);
    assert!(reader.step().is_err());
    drop(reader);
    assert!(conn.execute("UPDATE t SET v=999 WHERE id=2").is_err());
    assert_eq!(
        conn.last_storage_error().unwrap().transaction_id(),
        Some(id)
    );
    let check = db.connect().unwrap();
    assert_eq!(
        query(&check, "SELECT v FROM t ORDER BY id"),
        vec![vec![json!(11)], vec![json!(21)]]
    );
    check.execute("UPDATE t SET v=22 WHERE id=2").unwrap();
    assert_eq!(db.resolve(id).unwrap(), Outcome::Commit);
    assert_eq!(
        query(&check, "SELECT v FROM t ORDER BY id"),
        vec![vec![json!(11)], vec![json!(22)]]
    );
}

// Keep this matrix aligned with scripts/sql/oracles/successor.c. Lifecycle
// interleaving on one connection cannot be expressed as a sequential SQL file.
#[test]
fn sql_reader_survives_commit_or_rollback_and_later_writes_like_sqlite() {
    let db = database();
    let conn = db.connect().unwrap();
    conn.execute(
        "CREATE TABLE t(id INTEGER PRIMARY KEY,k INTEGER,v INTEGER); CREATE INDEX ix ON t(k)",
    )
    .unwrap();
    for commit in [false, true] {
        for write in [false, true] {
            for explicit in [false, true] {
                for access in 0..3 {
                    eprintln!("successor commit={commit} write={write} explicit={explicit} access={access}");
                    conn.execute(
                        "DELETE FROM t; INSERT INTO t VALUES(1,1,10),(2,2,20),(3,3,30); BEGIN",
                    )
                    .unwrap();
                    if write {
                        conn.execute("UPDATE t SET v=11 WHERE id=1").unwrap();
                    }
                    let sql = match access {
                        0 => "SELECT id,v FROM t ORDER BY id",
                        1 => "SELECT id,v FROM t INDEXED BY ix ORDER BY k",
                        _ => "SELECT id,v FROM t ORDER BY id+0",
                    };
                    let mut reader = conn.prepare(sql).unwrap();
                    assert!(matches!(
                        reader.step().unwrap(),
                        turso_core::StepResult::Row
                    ));
                    assert_eq!(
                        reader.row().unwrap().get::<i64>(1).unwrap(),
                        if write { 11 } else { 10 }
                    );
                    conn.execute(if commit { "COMMIT" } else { "ROLLBACK" })
                        .unwrap();
                    assert!(conn.get_auto_commit());
                    if explicit {
                        conn.execute("BEGIN; SAVEPOINT next").unwrap();
                    }
                    conn.execute("UPDATE t SET v=21 WHERE id=2").unwrap();
                    assert!(matches!(
                        reader.step().unwrap(),
                        turso_core::StepResult::Row
                    ));
                    assert_eq!(reader.row().unwrap().get::<i64>(0).unwrap(), 2);
                    assert_eq!(
                        reader.row().unwrap().get::<i64>(1).unwrap(),
                        if access == 2 { 20 } else { 21 }
                    );
                    if explicit {
                        conn.execute("ROLLBACK TO next; UPDATE t SET v=31 WHERE id=3; COMMIT")
                            .unwrap();
                    } else {
                        conn.execute("UPDATE t SET v=31 WHERE id=3").unwrap();
                    }
                    assert!(matches!(
                        reader.step().unwrap(),
                        turso_core::StepResult::Row
                    ));
                    assert_eq!(reader.row().unwrap().get::<i64>(0).unwrap(), 3);
                    assert_eq!(
                        reader.row().unwrap().get::<i64>(1).unwrap(),
                        if access == 2 { 30 } else { 31 }
                    );
                    assert!(matches!(
                        reader.step().unwrap(),
                        turso_core::StepResult::Done
                    ));
                    drop(reader);
                    assert_eq!(
                        query(&conn, "SELECT v FROM t ORDER BY id"),
                        vec![
                            vec![json!(if commit && write { 11 } else { 10 })],
                            vec![json!(if explicit { 20 } else { 21 })],
                            vec![json!(31)],
                        ]
                    );
                }
            }
        }
    }
}

#[test]
fn sql_stale_completed_reader_refuses_even_zero_row_writes_and_keeps_its_rows() {
    let db = database();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE t(id INTEGER PRIMARY KEY,v); INSERT INTO t VALUES(1,10),(2,20)")
        .unwrap();
    let other = db.connect().unwrap();
    for commit in [false, true] {
        for change_back in [false, true] {
            conn.execute("UPDATE t SET v=20 WHERE id=2; BEGIN; UPDATE t SET v=11 WHERE id=1")
                .unwrap();
            let mut reader = conn.prepare("SELECT id,v FROM t ORDER BY id").unwrap();
            assert!(matches!(
                reader.step().unwrap(),
                turso_core::StepResult::Row
            ));
            conn.execute(if commit { "COMMIT" } else { "ROLLBACK" })
                .unwrap();
            other.execute("UPDATE t SET v=21 WHERE id=2").unwrap();
            if change_back {
                other.execute("UPDATE t SET v=20 WHERE id=2").unwrap();
            }
            conn.execute("BEGIN; SAVEPOINT next").unwrap();
            assert!(matches!(
                conn.execute("UPDATE t SET v=99 WHERE id=999"),
                Err(turso_core::LimboError::BusySnapshot)
            ));
            assert!(!conn.get_auto_commit());
            assert_eq!(
                query(&conn, "SELECT v FROM t WHERE id=2"),
                vec![vec![json!(20)]]
            );
            conn.execute("ROLLBACK TO next; ROLLBACK").unwrap();
            assert!(matches!(
                reader.step().unwrap(),
                turso_core::StepResult::Row
            ));
            assert_eq!(reader.row().unwrap().get::<i64>(1).unwrap(), 20);
            assert!(matches!(
                reader.step().unwrap(),
                turso_core::StepResult::Done
            ));
            drop(reader);
            conn.execute("UPDATE t SET v=22 WHERE id=2").unwrap();
            assert_eq!(
                query(&conn, "SELECT v FROM t WHERE id=2"),
                vec![vec![json!(22)]]
            );
        }
    }
}
