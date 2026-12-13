use super::*;

fn mode(conn: &Connection) -> i64 {
    integers(conn, "PRAGMA auto_vacuum")[0][0]
}

#[test]
fn modes_and_token_spellings_match_sqlite() {
    for (token, expected) in [
        ("none", 0),
        ("full", 1),
        ("incremental", 2),
        ("'full'", 1),
        ("2.9", 2),
        ("1e9", 1),
        ("0x1", 1),
        ("' 2tail'", 0),
        ("4294967297", 0),
        ("+2", 2),
        ("-1", 0),
    ] {
        let (_, db) = database();
        let conn = db.connect().unwrap();
        conn.execute(format!("PRAGMA auto_vacuum={token}")).unwrap();
        assert_eq!(mode(&conn), expected, "{token}");
        drop(conn);
        assert_eq!(mode(&db.connect().unwrap()), expected, "reopen {token}");
    }
}

#[test]
fn capability_changes_wait_for_vacuum_and_enabled_modes_change_in_place() {
    for initial in 0..=2 {
        for requested in 0..=2 {
            let (_, db) = database();
            let conn = db.connect().unwrap();
            conn.execute(format!("PRAGMA auto_vacuum={initial}; CREATE TABLE t(v); INSERT INTO t VALUES(7); PRAGMA auto_vacuum={requested}")).unwrap();
            let expected = if initial == 0 || requested == 0 {
                initial
            } else {
                requested
            };
            assert_eq!(mode(&conn), expected);
            assert_eq!(integers(&conn, "SELECT v FROM t"), [vec![7]]);
            drop(conn);
            assert_eq!(mode(&db.connect().unwrap()), expected);
        }
    }
}

#[test]
fn preparation_and_rollback_cache_last_until_a_real_database_read() {
    let (_, db) = database();
    let conn = db.connect().unwrap();
    conn.execute("PRAGMA auto_vacuum=full; CREATE TABLE t(v)")
        .unwrap();
    drop(conn.prepare("PRAGMA auto_vacuum=incremental").unwrap());
    assert_eq!(mode(&conn), 2);
    assert!(integers(&conn, "SELECT * FROM t").is_empty());
    assert_eq!(mode(&conn), 1);
    conn.execute("BEGIN; PRAGMA auto_vacuum=incremental; ROLLBACK")
        .unwrap();
    assert_eq!(mode(&conn), 2);
    assert!(integers(&conn, "SELECT * FROM t").is_empty());
    assert_eq!(mode(&conn), 1);
}

#[test]
fn full_mode_reclaims_free_units_only_at_commit() {
    let (_, db) = database();
    let conn = db.connect().unwrap();
    conn.execute("PRAGMA page_size=512; PRAGMA auto_vacuum=full; CREATE TABLE t(v); INSERT INTO t VALUES(zeroblob(8192))").unwrap();
    let allocated = integers(&conn, "PRAGMA page_count")[0][0];
    conn.execute("BEGIN; DELETE FROM t").unwrap();
    assert!(integers(&conn, "PRAGMA freelist_count")[0][0] > 0);
    assert_eq!(integers(&conn, "PRAGMA page_count")[0][0], allocated);
    conn.execute("ROLLBACK").unwrap();
    assert_eq!(integers(&conn, "SELECT length(v) FROM t"), [vec![8192]]);
    conn.execute("BEGIN; DELETE FROM t; COMMIT").unwrap();
    assert_eq!(integers(&conn, "PRAGMA freelist_count"), [vec![0]]);
    assert!(integers(&conn, "PRAGMA page_count")[0][0] < allocated);
    assert!(integers(&db.connect().unwrap(), "SELECT * FROM t").is_empty());
}

#[test]
fn incremental_steps_have_zero_columns_obey_limits_and_rollback() {
    for initial in 0..=2 {
        for (argument, limit) in [
            ("1", 1),
            ("2.9", 2),
            ("'2tail'", 2),
            ("0x2", 2),
            ("0", i64::MAX),
            ("-1", i64::MAX),
            ("'bad'", i64::MAX),
            ("2147483648", i64::MAX),
            ("", i64::MAX),
        ] {
            let (_, db) = database();
            let conn = db.connect().unwrap();
            conn.execute(format!("PRAGMA page_size=512; PRAGMA auto_vacuum={initial}; CREATE TABLE t(v); INSERT INTO t VALUES(zeroblob(8192)); BEGIN; DELETE FROM t; SAVEPOINT s")).unwrap();
            let free = integers(&conn, "PRAGMA freelist_count")[0][0];
            let pages = integers(&conn, "PRAGMA page_count")[0][0];
            assert!(free > 2);
            let sql = if argument.is_empty() {
                "PRAGMA incremental_vacuum".to_owned()
            } else {
                format!("PRAGMA incremental_vacuum({argument})")
            };
            let mut statement = conn.prepare(&sql).unwrap();
            assert_eq!(statement.num_columns(), 0);
            let mut rows = 0;
            statement
                .run_with_row_callback(|row| {
                    assert_eq!(row.get_values().count(), 0);
                    rows += 1;
                    Ok(())
                })
                .unwrap();
            drop(statement);
            let reclaimed = if initial == 0 { 0 } else { free.min(limit) };
            assert_eq!(rows, reclaimed, "mode={initial}, argument={argument}");
            assert_eq!(
                integers(&conn, "PRAGMA freelist_count"),
                [vec![free - reclaimed]]
            );
            assert_eq!(
                integers(&conn, "PRAGMA page_count"),
                [vec![pages - reclaimed]]
            );
            conn.execute("ROLLBACK TO s; RELEASE s").unwrap();
            assert_eq!(integers(&conn, "PRAGMA freelist_count"), [vec![free]]);
            conn.execute("ROLLBACK").unwrap();
            assert_eq!(integers(&conn, "SELECT length(v) FROM t"), [vec![8192]]);
        }
    }
}

#[test]
fn incremental_reset_preserves_completed_steps_and_outer_rollback_undoes_them() {
    for transaction in [false, true] {
        let (_, db) = database();
        let conn = db.connect().unwrap();
        conn.execute("PRAGMA page_size=512; PRAGMA auto_vacuum=2; CREATE TABLE t(v); INSERT INTO t VALUES(zeroblob(8192)); DELETE FROM t").unwrap();
        let free = integers(&conn, "PRAGMA freelist_count")[0][0];
        if transaction {
            conn.execute("BEGIN").unwrap();
        }
        let mut statement = conn.prepare("PRAGMA incremental_vacuum(3)").unwrap();
        assert!(matches!(
            statement.step().unwrap(),
            mako_sql::StepResult::Row
        ));
        assert_eq!(statement.row().unwrap().get_values().count(), 0);
        statement.reset().unwrap();
        drop(statement);
        assert_eq!(integers(&conn, "PRAGMA freelist_count"), [vec![free - 1]]);
        if transaction {
            conn.execute("ROLLBACK").unwrap();
            assert_eq!(integers(&conn, "PRAGMA freelist_count"), [vec![free]]);
        } else {
            assert_eq!(
                integers(&db.connect().unwrap(), "PRAGMA freelist_count"),
                [vec![free - 1]]
            );
        }
    }
}

#[test]
fn incremental_requires_write_admission_even_without_free_units() {
    for initial in 0..=2 {
        let (_, db) = database();
        let conn = db.connect().unwrap();
        conn.execute(format!(
            "PRAGMA auto_vacuum={initial}; CREATE TABLE t(v); PRAGMA query_only=1"
        ))
        .unwrap();
        let mut statement = conn.prepare("PRAGMA incremental_vacuum(1)").unwrap();
        assert!(matches!(
            statement.step(),
            Err(mako_sql::LimboError::ReadOnly)
        ));
        drop(statement);
        let readonly = db.connect_readonly().unwrap();
        let mut statement = readonly.prepare("PRAGMA incremental_vacuum(1)").unwrap();
        assert!(matches!(
            statement.step(),
            Err(mako_sql::LimboError::ReadOnly)
        ));
    }
}

#[test]
fn incremental_vacuum_materializes_an_empty_database() {
    let (_, db) = database();
    let conn = db.connect().unwrap();
    assert_eq!(integers(&conn, "PRAGMA page_count"), [vec![0]]);
    assert!(integers(&conn, "PRAGMA incremental_vacuum").is_empty());
    assert_eq!(integers(&conn, "PRAGMA page_count"), [vec![1]]);
}

#[test]
fn incremental_vacuum_selects_the_attached_catalog_and_keeps_other_readers() {
    let backend = Arc::new(MemoryBackend::new([1]));
    let main = Database::new(backend.clone(), 1, [7; 16]);
    let aux = Database::new(backend, 1, [8; 16]);
    main.initialize().unwrap();
    aux.initialize().unwrap();
    let main = main.with_catalog("other", &aux).unwrap();
    let conn = main.connect().unwrap();
    conn.execute("ATTACH 'other' AS aux; PRAGMA main.auto_vacuum=incremental; PRAGMA aux.auto_vacuum=incremental; CREATE TABLE main.t(v); CREATE TABLE aux.t(v); INSERT INTO main.t VALUES(zeroblob(8192)); INSERT INTO aux.t VALUES(zeroblob(8192))").unwrap();
    let reader = aux.connect().unwrap();
    reader.execute("BEGIN").unwrap();
    assert_eq!(integers(&reader, "SELECT length(v) FROM t"), [vec![8192]]);
    conn.execute("DELETE FROM main.t; DELETE FROM aux.t")
        .unwrap();
    let main_free = integers(&conn, "PRAGMA main.freelist_count")[0][0];
    let aux_free = integers(&conn, "PRAGMA aux.freelist_count")[0][0];
    assert!(main_free > 0 && aux_free > 0);
    assert_eq!(
        integers(&conn, "PRAGMA aux.incremental_vacuum(1)"),
        [Vec::<i64>::new()]
    );
    assert_eq!(
        integers(&conn, "PRAGMA main.freelist_count"),
        [vec![main_free]]
    );
    assert_eq!(
        integers(&conn, "PRAGMA aux.freelist_count"),
        [vec![aux_free - 1]]
    );
    assert_eq!(integers(&reader, "SELECT length(v) FROM t"), [vec![8192]]);
    reader.execute("COMMIT").unwrap();
    assert!(integers(&reader, "SELECT * FROM t").is_empty());
}
