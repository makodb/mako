use super::*;

fn verify(db: *mut sqlite::sqlite3) {
    assert_eq!(scalar(db, c"SELECT count(*) FROM t"), 15);
    assert_eq!(scalar(db, c"SELECT sum(v) FROM t"), 12_072);
    assert_eq!(scalar(db, c"SELECT count(*) FROM t WHERE id=99"), 0);
    for case in 0..12 {
        let sql = CString::new(format!(
            "SELECT id FROM t INDEXED BY by_value WHERE v={}",
            1000 + case
        ))
        .unwrap();
        assert_eq!(scalar(db, &sql), 100 + case);
    }
}

fn restart(journal: &str) {
    let cluster = Arc::new(support::Cluster::new_sql());
    let database = Database::new(cluster.clone(), 1, [63; 16]);
    database.initialize().unwrap();
    let registration = register(c"writer-rollback-restart", database).unwrap();
    let db = open(c"writer-rollback-restart", sqlite::SQLITE_OPEN_READWRITE);
    let reader = open(c"writer-rollback-restart", sqlite::SQLITE_OPEN_READWRITE);
    execute(db, &format!("PRAGMA journal_mode={journal}"));
    execute(
        db,
        "CREATE TABLE t(id INTEGER PRIMARY KEY,v INTEGER UNIQUE); \
         CREATE INDEX by_value ON t(v); INSERT INTO t VALUES(1,1),(2,2),(3,3)",
    );
    let mut case = 0;
    for finish in 0..3 {
        for generations in [1, 3] {
            for explicit in [false, true] {
                let before = 3 + case;
                let mut writers = Vec::new();
                for _ in 0..generations {
                    execute(db, "BEGIN; INSERT INTO t VALUES(99,990)");
                    let writer = prepare(db, c"UPDATE t SET v=v+100 RETURNING id,v");
                    assert_eq!(unsafe { sqlite::sqlite3_step(writer) }, sqlite::SQLITE_ROW);
                    execute(db, "ROLLBACK");
                    writers.push(writer);
                }
                assert_eq!(scalar(reader, c"SELECT count(*) FROM t"), before);
                if explicit {
                    execute(db, "BEGIN");
                }
                execute(
                    db,
                    &format!("INSERT INTO t VALUES({},{})", 100 + case, 1000 + case),
                );
                assert_eq!(scalar(reader, c"SELECT count(*) FROM t"), before);
                if explicit {
                    assert_eq!(exec(db, "COMMIT"), sqlite::SQLITE_BUSY);
                }
                while let Some(writer) = writers.pop() {
                    if finish == 0 {
                        let mut rows = 0;
                        loop {
                            let result = unsafe { sqlite::sqlite3_step(writer) };
                            if result == sqlite::SQLITE_DONE {
                                break;
                            }
                            assert_eq!(result, sqlite::SQLITE_ROW);
                            rows += 1;
                            assert!(rows <= before);
                        }
                        assert_eq!(rows, before);
                        assert_eq!(unsafe { sqlite::sqlite3_reset(writer) }, sqlite::SQLITE_OK);
                    } else if finish == 1 {
                        assert_eq!(unsafe { sqlite::sqlite3_reset(writer) }, sqlite::SQLITE_OK);
                    }
                    assert_eq!(
                        unsafe { sqlite::sqlite3_finalize(writer) },
                        sqlite::SQLITE_OK
                    );
                    let deferred = explicit || !writers.is_empty();
                    assert_eq!(
                        scalar(reader, c"SELECT count(*) FROM t"),
                        before + i64::from(!deferred)
                    );
                    if explicit && !writers.is_empty() {
                        assert_eq!(exec(db, "COMMIT"), sqlite::SQLITE_BUSY);
                    }
                }
                if explicit {
                    execute(db, "COMMIT");
                }
                assert_eq!(scalar(reader, c"SELECT count(*) FROM t"), before + 1);
                case += 1;
            }
        }
    }
    assert_eq!(case, 12);
    verify(db);
    assert_eq!(unsafe { sqlite::sqlite3_close(reader) }, sqlite::SQLITE_OK);
    assert_eq!(unsafe { sqlite::sqlite3_close(db) }, sqlite::SQLITE_OK);
    drop(registration);
    let cluster = match Arc::try_unwrap(cluster) {
        Ok(cluster) => cluster,
        Err(_) => panic!("closed writer statements retained the Mako runtime"),
    };
    let database = Database::new(Arc::new(cluster.reopen()), 1, [63; 16]);
    database.initialize().unwrap();
    let registration = register(c"writer-rollback-restart", database).unwrap();
    let db = open(c"writer-rollback-restart", sqlite::SQLITE_OPEN_READWRITE);
    verify(db);
    assert_eq!(unsafe { sqlite::sqlite3_close(db) }, sqlite::SQLITE_OK);
    drop(registration);
}

#[test]
fn wal_restart() {
    restart("WAL");
}

#[test]
fn rollback_restart() {
    restart("DELETE");
}
