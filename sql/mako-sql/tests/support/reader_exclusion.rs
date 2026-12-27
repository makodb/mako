//! A rollback-journal history shared by MemoryBackend and both native engines.
use mako_sql::{Connection, Database, JournalPolicy, StepResult};

fn busy(conn: &Connection, sql: &str) {
    let err = conn.execute(sql).unwrap_err();
    assert_eq!(err.sqlite_extended_result_code(), 5, "{sql}: {err:?}");
}

fn values(conn: &Connection) -> Vec<i64> {
    let mut stmt = conn.prepare("SELECT v FROM t ORDER BY id").unwrap();
    let mut rows = Vec::new();
    stmt.run_with_row_callback(|row| {
        rows.push(row.get::<i64>(0).unwrap());
        Ok(())
    })
    .unwrap();
    rows
}

pub fn rollback_readers(db: Database) {
    db.initialize_with_policy(JournalPolicy::Rollback).unwrap();
    let reader = db.connect().unwrap();
    reader
        .execute("CREATE TABLE t(id INTEGER PRIMARY KEY,v); INSERT INTO t VALUES(1,10),(2,20)")
        .unwrap();
    let writer = db.connect().unwrap();
    let late = db.connect().unwrap();

    // An exported reader outlives COMMIT. Only that reader can still drain
    // while the pending writer prevents fresh captures.
    reader.execute("BEGIN").unwrap();
    let mut stmt = reader.prepare("SELECT v FROM t ORDER BY id").unwrap();
    assert!(matches!(stmt.step().unwrap(), StepResult::Row));
    reader.execute("COMMIT").unwrap();
    writer
        .execute("BEGIN IMMEDIATE; UPDATE t SET v=v+1")
        .unwrap();
    busy(&writer, "COMMIT");
    assert!(!writer.get_auto_commit());
    busy(&late, "SELECT * FROM t");
    assert_eq!(values(&writer), [11, 21]);
    assert!(matches!(stmt.step().unwrap(), StepResult::Row));
    assert_eq!(stmt.row().unwrap().get::<i64>(0).unwrap(), 20);
    drop(stmt);
    writer.execute("COMMIT").unwrap();
    assert_eq!(values(&late), [11, 21]);

    // Undo releases the pending gate without forcing the old reader out.
    reader.execute("BEGIN; SELECT * FROM t").unwrap();
    writer.execute("SAVEPOINT outer; UPDATE t SET v=0").unwrap();
    busy(&writer, "RELEASE outer");
    busy(&late, "SELECT * FROM t");
    writer.execute("ROLLBACK").unwrap();
    assert_eq!(values(&late), [11, 21]);
    reader.execute("ROLLBACK").unwrap();

    // A completed source can upgrade while retaining its own cursor.
    reader.execute("BEGIN").unwrap();
    let mut old = reader.prepare("SELECT v FROM t ORDER BY id").unwrap();
    assert!(matches!(old.step().unwrap(), StepResult::Row));
    reader.execute("COMMIT").unwrap();
    reader
        .execute("BEGIN EXCLUSIVE; UPDATE t SET v=v+1")
        .unwrap();
    busy(&late, "SELECT * FROM t");
    reader.execute("ROLLBACK").unwrap();
    assert!(matches!(old.step().unwrap(), StepResult::Row));
    assert_eq!(old.row().unwrap().get::<i64>(0).unwrap(), 21);
    drop(old);
    assert_eq!(values(&late), [11, 21]);
}

pub fn journal_wait_cancellation(db: Database) {
    db.initialize_with_policy(JournalPolicy::Rollback).unwrap();
    let a = db.connect().unwrap();
    a.execute("CREATE TABLE t(id INTEGER PRIMARY KEY,v); INSERT INTO t VALUES(1,11)")
        .unwrap();
    let b = db.connect().unwrap();
    let c = db.connect().unwrap();
    b.execute("BEGIN; SELECT v FROM t").unwrap();
    a.set_busy_handler(Some(Box::new(|_| 1)));
    for action in ["reset", "drop", "interrupt"] {
        let mut change = a.prepare("PRAGMA journal_mode=WAL").unwrap();
        let StepResult::Sleep { duration } = change.step().unwrap() else {
            panic!("expected pending journal change");
        };
        busy(&c, "SELECT v FROM t");
        match action {
            "reset" => change.reset().unwrap(),
            "interrupt" => {
                a.interrupt();
                std::thread::sleep(duration);
                assert!(matches!(change.step().unwrap(), StepResult::Interrupt));
            }
            _ => (),
        }
        if action != "drop" {
            assert_eq!(values(&c), [11]);
        }
        drop(change);
        assert!(a.get_auto_commit());
        assert_eq!(values(&c), [11]);
        assert_eq!(values(&b), [11]);
    }
    b.execute("ROLLBACK").unwrap();
    a.set_busy_handler(None);
    a.execute("PRAGMA journal_mode=WAL").unwrap();
    assert_eq!(values(&c), [11]);
}
