use super::*;
use turso_core::{LimboError, StepResult};

#[test]
fn sql_reports_its_wal_policy_without_changing_transaction_state() {
    let db = database();
    let a = db.connect().unwrap();
    a.execute("CREATE TABLE t(id INTEGER PRIMARY KEY,v); INSERT INTO t VALUES(1,10)")
        .unwrap();
    let b = db.connect().unwrap();
    for begin in [None, Some("BEGIN"), Some("BEGIN IMMEDIATE")] {
        if let Some(begin) = begin {
            a.execute(begin).unwrap();
            a.execute("SELECT * FROM t").unwrap();
        }
        let state = a.get_tx_state();
        for sql in [
            "PRAGMA journal_mode",
            "PRAGMA main.journal_mode",
            "PRAGMA journal_mode=WAL",
            "PRAGMA main.journal_mode('wAl')",
            "PRAGMA journal_mode=unrecognized_mode",
        ] {
            assert_eq!(query(&a, sql), vec![vec![json!("wal")]], "{sql}");
            assert_eq!(a.get_auto_commit(), begin.is_none(), "{sql}");
            assert_eq!(a.get_tx_state(), state, "{sql}");
        }
        if begin.is_some() {
            a.execute("ROLLBACK").unwrap();
        }
    }
    assert_eq!(query(&b, "PRAGMA journal_mode"), vec![vec![json!("wal")]]);
    assert_eq!(query(&b, "SELECT v FROM t"), vec![vec![json!(10)]]);
}

#[test]
fn sql_journal_controls_preserve_a_reserved_transaction() {
    let db = database();
    let a = db.connect().unwrap();
    let b = db.connect().unwrap();
    a.execute("CREATE TABLE t(v); BEGIN IMMEDIATE; INSERT INTO t VALUES(11)")
        .unwrap();
    assert_eq!(
        query(&a, "PRAGMA wal_autocheckpoint"),
        vec![vec![json!(1000)]]
    );
    assert_eq!(
        query(&a, "PRAGMA temp.wal_autocheckpoint=1"),
        vec![vec![json!(1)]]
    );
    assert_eq!(
        query(&a, "PRAGMA main.wal_autocheckpoint"),
        vec![vec![json!(1)]]
    );
    assert_eq!(
        query(&b, "PRAGMA wal_autocheckpoint"),
        vec![vec![json!(1000)]]
    );
    assert!(!a.get_auto_commit());
    for sql in ["PRAGMA locking_mode", "PRAGMA locking_mode=EXCLUSIVE"] {
        assert!(
            matches!(a.execute(sql), Err(LimboError::InvalidArgument(_))),
            "{sql}"
        );
        assert!(!a.get_auto_commit());
        assert_eq!(
            b.execute("BEGIN IMMEDIATE")
                .unwrap_err()
                .sqlite_result_code(),
            5
        );
    }
    assert_eq!(
        a.execute("PRAGMA wal_checkpoint")
            .unwrap_err()
            .sqlite_result_code(),
        6
    );
    assert_eq!(query(&a, "PRAGMA synchronous"), vec![vec![json!(2)]]);
    assert_eq!(
        a.execute("PRAGMA synchronous=OFF")
            .unwrap_err()
            .sqlite_result_code(),
        1
    );
    assert!(!a.get_auto_commit());
    assert_eq!(
        b.execute("BEGIN IMMEDIATE")
            .unwrap_err()
            .sqlite_result_code(),
        5
    );
    a.execute("COMMIT").unwrap();
    assert_eq!(query(&b, "SELECT v FROM t"), vec![vec![json!(11)]]);
    b.execute("BEGIN IMMEDIATE; ROLLBACK").unwrap();
}

#[test]
fn sql_wal_exclusive_keeps_old_readers_and_refuses_stale_writer_upgrade() {
    let db = database();
    let a = db.connect().unwrap();
    a.execute("CREATE TABLE t(id INTEGER PRIMARY KEY,v); INSERT INTO t VALUES(1,10),(2,20)")
        .unwrap();
    let b = db.connect().unwrap();
    let c = db.connect().unwrap();
    let mut reader = b.prepare("SELECT v FROM t ORDER BY id").unwrap();
    assert!(matches!(reader.step().unwrap(), StepResult::Row));
    a.execute("BEGIN EXCLUSIVE; SAVEPOINT s; UPDATE t SET v=99; ROLLBACK TO s; RELEASE s")
        .unwrap();
    assert_eq!(
        query(&c, "SELECT v FROM t ORDER BY id"),
        vec![vec![json!(10)], vec![json!(20)]]
    );
    assert_eq!(
        c.execute("BEGIN EXCLUSIVE")
            .unwrap_err()
            .sqlite_result_code(),
        5
    );
    assert_eq!(
        b.execute("BEGIN EXCLUSIVE")
            .unwrap_err()
            .sqlite_result_code(),
        5
    );
    a.execute("UPDATE t SET v=21 WHERE id=2; COMMIT").unwrap();
    assert_eq!(
        b.execute("BEGIN EXCLUSIVE")
            .unwrap_err()
            .sqlite_extended_result_code(),
        517
    );
    assert!(b.get_auto_commit());
    assert!(matches!(reader.step().unwrap(), StepResult::Row));
    assert_eq!(reader.row().unwrap().get::<i64>(0).unwrap(), 20);
    drop(reader);
    b.execute("BEGIN EXCLUSIVE; COMMIT").unwrap();
    assert_eq!(
        query(&b, "SELECT v FROM t WHERE id=2"),
        vec![vec![json!(21)]]
    );
}

#[test]
fn sql_suspended_journal_query_defers_later_writes_until_its_cursor_finishes() {
    for policy in [
        mako_sql::JournalPolicy::Wal,
        mako_sql::JournalPolicy::Rollback,
    ] {
        let db = Database::new(Arc::new(support::Cluster::new_sql()), 1, [7; 16]);
        db.initialize_with_policy(policy).unwrap();
        let a = db.connect().unwrap();
        a.execute("CREATE TABLE t(id INTEGER PRIMARY KEY,v); INSERT INTO t VALUES(1,10)")
            .unwrap();
        let b = db.connect().unwrap();
        for finish in ["done", "reset", "drop"] {
            a.execute("DELETE FROM t WHERE id=2").unwrap();
            let mut journal = a.prepare("PRAGMA journal_mode").unwrap();
            assert!(matches!(journal.step().unwrap(), StepResult::Row));
            assert!(!a.is_in_write_tx());
            a.execute("INSERT INTO t VALUES(2,20)").unwrap();
            assert!(a.get_auto_commit());
            assert!(a.is_in_write_tx());
            assert_eq!(query(&b, "SELECT count(*) FROM t"), vec![vec![json!(1)]]);
            assert_eq!(
                a.execute("SAVEPOINT newmark")
                    .unwrap_err()
                    .sqlite_result_code(),
                5
            );
            match finish {
                "done" => assert!(matches!(journal.step().unwrap(), StepResult::Done)),
                "reset" => {
                    journal.reset().unwrap();
                }
                "drop" => (),
                _ => unreachable!(),
            }
            drop(journal);
            assert!(!a.is_in_write_tx());
            assert_eq!(
                query(&b, "SELECT v FROM t WHERE id=2"),
                vec![vec![json!(20)]]
            );
        }
    }
}

#[test]
fn sql_suspended_journal_query_blocks_explicit_commit_and_outer_release() {
    let db = database();
    let a = db.connect().unwrap();
    a.execute("CREATE TABLE t(id INTEGER PRIMARY KEY,v); INSERT INTO t VALUES(1,10)")
        .unwrap();
    let b = db.connect().unwrap();
    for (begin, finish) in [("BEGIN", "COMMIT"), ("SAVEPOINT outer", "RELEASE outer")] {
        a.execute(begin).unwrap();
        let mut journal = a.prepare("PRAGMA journal_mode").unwrap();
        assert!(matches!(journal.step().unwrap(), StepResult::Row));
        a.execute("UPDATE t SET v=v+1 WHERE id=1").unwrap();
        assert_eq!(a.execute(finish).unwrap_err().sqlite_result_code(), 5);
        assert!(!a.get_auto_commit());
        let own = query(&a, "SELECT v FROM t WHERE id=1");
        assert_ne!(query(&b, "SELECT v FROM t WHERE id=1"), own);
        drop(journal);
        assert!(!a.get_auto_commit());
        a.execute(finish).unwrap();
        assert_eq!(query(&b, "SELECT v FROM t WHERE id=1"), own);
    }
}

#[test]
fn sql_journal_query_preserves_prior_writes_on_abort_and_fail() {
    for policy in [
        mako_sql::JournalPolicy::Wal,
        mako_sql::JournalPolicy::Rollback,
    ] {
        let db = Database::new(Arc::new(support::Cluster::new_sql()), 1, [7; 16]);
        db.initialize_with_policy(policy).unwrap();
        let a = db.connect().unwrap();
        let b = db.connect().unwrap();
        a.execute("CREATE TABLE t(id INTEGER PRIMARY KEY,v UNIQUE); INSERT INTO t VALUES(1,10)")
            .unwrap();
        for fail in [false, true] {
            a.execute("DELETE FROM t WHERE id>1").unwrap();
            let mut journal = a.prepare("PRAGMA journal_mode").unwrap();
            assert!(matches!(journal.step().unwrap(), StepResult::Row));
            a.execute("INSERT INTO t VALUES(2,20)").unwrap();
            let sql = if fail {
                "INSERT OR FAIL INTO t VALUES(3,30),(4,20)"
            } else {
                "INSERT INTO t VALUES(3,30),(4,20)"
            };
            assert_eq!(a.execute(sql).unwrap_err().sqlite_result_code(), 19);
            let count = if fail { 3 } else { 2 };
            assert_eq!(
                query(&a, "SELECT count(*) FROM t"),
                vec![vec![json!(count)]]
            );
            assert_eq!(query(&b, "SELECT count(*) FROM t"), vec![vec![json!(1)]]);
            drop(journal);
            assert_eq!(
                query(&b, "SELECT count(*) FROM t"),
                vec![vec![json!(count)]]
            );
        }
    }
}

#[test]
fn sql_journal_query_rolls_back_on_deferred_fk_failure_and_interrupt() {
    for policy in [
        mako_sql::JournalPolicy::Wal,
        mako_sql::JournalPolicy::Rollback,
    ] {
        let db = Database::new(Arc::new(support::Cluster::new_sql()), 1, [7; 16]);
        db.initialize_with_policy(policy).unwrap();
        let a = db.connect().unwrap();
        let b = db.connect().unwrap();
        a.execute("PRAGMA foreign_keys=ON; CREATE TABLE parent(id INTEGER PRIMARY KEY); INSERT INTO parent VALUES(1); CREATE TABLE child(id INTEGER REFERENCES parent(id) DEFERRABLE INITIALLY DEFERRED)").unwrap();
        for interrupted in [false, true] {
            a.execute("DELETE FROM child").unwrap();
            let empty = a.get_tx_state();
            let mut journal = a.prepare("PRAGMA journal_mode").unwrap();
            assert!(matches!(journal.step().unwrap(), StepResult::Row));
            a.execute("INSERT INTO child VALUES(99)").unwrap();
            assert_eq!(
                query(&b, "SELECT count(*) FROM child"),
                vec![vec![json!(0)]]
            );
            if interrupted {
                a.interrupt();
                assert!(matches!(journal.step().unwrap(), StepResult::Interrupt));
            } else {
                assert_eq!(journal.step().unwrap_err().sqlite_result_code(), 19);
            }
            drop(journal);
            assert_eq!(a.get_tx_state(), empty);
            assert_eq!(
                query(&a, "SELECT count(*) FROM child"),
                vec![vec![json!(0)]]
            );
            a.execute("INSERT INTO child VALUES(1)").unwrap();
            assert_eq!(
                query(&b, "SELECT count(*) FROM child"),
                vec![vec![json!(1)]]
            );
        }
    }
}

#[test]
fn sql_journal_query_owns_completion_until_the_last_cursor_and_survives_rollback() {
    let db = database();
    let a = db.connect().unwrap();
    let b = db.connect().unwrap();
    a.execute("CREATE TABLE t(id INTEGER PRIMARY KEY)").unwrap();
    let mut first = a.prepare("PRAGMA journal_mode").unwrap();
    let mut last = a.prepare("PRAGMA journal_mode=WAL").unwrap();
    assert!(matches!(first.step().unwrap(), StepResult::Row));
    assert!(matches!(last.step().unwrap(), StepResult::Row));
    a.execute("BEGIN; INSERT INTO t VALUES(1); ROLLBACK; INSERT INTO t VALUES(2)")
        .unwrap();
    drop(first);
    assert_eq!(query(&b, "SELECT count(*) FROM t"), vec![vec![json!(0)]]);
    let mut reader = a.prepare("SELECT id FROM t").unwrap();
    assert!(matches!(reader.step().unwrap(), StepResult::Row));
    drop(last);
    assert_eq!(query(&b, "SELECT id FROM t"), vec![vec![json!(2)]]);
    assert!(!a.is_in_write_tx());
    drop(reader);
    let mut journal = a.prepare("PRAGMA journal_mode").unwrap();
    assert!(matches!(journal.step().unwrap(), StepResult::Row));
    let mut writer = a.prepare("INSERT INTO t VALUES(3) RETURNING id").unwrap();
    assert!(matches!(writer.step().unwrap(), StepResult::Row));
    drop(journal);
    assert_eq!(query(&b, "SELECT count(*) FROM t"), vec![vec![json!(1)]]);
    drop(writer);
    assert_eq!(query(&b, "SELECT count(*) FROM t"), vec![vec![json!(2)]]);
}

#[test]
fn sql_journal_query_holds_a_later_read_view_until_completion() {
    let db = database();
    let a = db.connect().unwrap();
    let b = db.connect().unwrap();
    a.execute("CREATE TABLE t(v); INSERT INTO t VALUES(10)")
        .unwrap();
    let empty = a.get_tx_state();
    let mut journal = a.prepare("PRAGMA journal_mode").unwrap();
    assert!(matches!(journal.step().unwrap(), StepResult::Row));
    assert_eq!(a.get_tx_state(), empty);
    assert_eq!(query(&a, "SELECT v FROM t"), vec![vec![json!(10)]]);
    assert_ne!(a.get_tx_state(), empty);
    b.execute("UPDATE t SET v=11").unwrap();
    assert_eq!(query(&a, "SELECT v FROM t"), vec![vec![json!(10)]]);
    drop(journal);
    assert_eq!(a.get_tx_state(), empty);
    assert_eq!(query(&a, "SELECT v FROM t"), vec![vec![json!(11)]]);
}

#[test]
fn sql_journal_query_preserves_private_schema_through_drop_error_and_reprepare() {
    for policy in [
        mako_sql::JournalPolicy::Wal,
        mako_sql::JournalPolicy::Rollback,
    ] {
        let db = Database::new(Arc::new(support::Cluster::new_sql()), 1, [7; 16]);
        db.initialize_with_policy(policy).unwrap();
        let a = db.connect().unwrap();
        let b = db.connect().unwrap();
        a.execute("CREATE TABLE t(id INTEGER PRIMARY KEY,v); INSERT INTO t VALUES(1,10)")
            .unwrap();
        let mut stale = a.prepare("SELECT * FROM t ORDER BY id").unwrap();
        let mut journal = a.prepare("PRAGMA journal_mode").unwrap();
        assert!(matches!(journal.step().unwrap(), StepResult::Row));
        a.execute("INSERT INTO t VALUES(2,20); CREATE INDEX ix ON t(v); ALTER TABLE t ADD COLUMN z DEFAULT 7").unwrap();
        for sql in ["DROP TABLE t", "DROP INDEX ix"] {
            assert_eq!(a.execute(sql).unwrap_err().sqlite_result_code(), 6, "{sql}");
            assert!(a.is_in_write_tx());
        }
        assert!(matches!(stale.step().unwrap(), StepResult::Row));
        assert_eq!(stale.row().unwrap().len(), 3);
        assert_eq!(stale.row().unwrap().get::<i64>(2).unwrap(), 7);
        assert!(matches!(stale.step().unwrap(), StepResult::Row));
        assert_eq!(stale.row().unwrap().get::<i64>(0).unwrap(), 2);
        drop(stale);
        assert_eq!(query(&b, "SELECT count(*) FROM t"), vec![vec![json!(1)]]);
        drop(journal);
        assert_eq!(
            query(&b, "SELECT sum(z) FROM t INDEXED BY ix"),
            vec![vec![json!(14)]]
        );
        a.execute("DROP INDEX ix; DROP TABLE t").unwrap();
    }
}

#[test]
fn sql_journal_query_busy_completion_rolls_back_its_deferred_writes() {
    let db = Database::new(Arc::new(support::Cluster::new_sql()), 1, [7; 16]);
    db.initialize_with_policy(mako_sql::JournalPolicy::Rollback)
        .unwrap();
    let a = db.connect().unwrap();
    let b = db.connect().unwrap();
    a.execute("CREATE TABLE t(id INTEGER PRIMARY KEY); INSERT INTO t VALUES(1)")
        .unwrap();
    for finish in ["done", "reset", "drop"] {
        let empty = a.get_tx_state();
        let mut journal = a.prepare("PRAGMA journal_mode").unwrap();
        assert!(matches!(journal.step().unwrap(), StepResult::Row));
        a.execute("INSERT INTO t VALUES(2)").unwrap();
        let mut reader = b.prepare("SELECT id FROM t").unwrap();
        assert!(matches!(reader.step().unwrap(), StepResult::Row));
        match finish {
            "done" => assert!(matches!(journal.step().unwrap(), StepResult::Busy)),
            "reset" => assert_eq!(journal.reset().unwrap_err().sqlite_result_code(), 5),
            "drop" => (),
            _ => unreachable!(),
        }
        drop(journal);
        assert_eq!(a.get_tx_state(), empty);
        drop(reader);
        assert_eq!(query(&b, "SELECT count(*) FROM t"), vec![vec![json!(1)]]);
    }
}

#[cfg(feature = "test-hooks")]
#[test]
fn sql_journal_query_lost_commit_reply_keeps_original_identity_without_replay() {
    for policy in [
        mako_sql::JournalPolicy::Wal,
        mako_sql::JournalPolicy::Rollback,
    ] {
        let db = Database::new(Arc::new(support::Cluster::new_sql()), 1, [7; 16]);
        db.initialize_with_policy(policy).unwrap();
        let a = db.connect().unwrap();
        a.execute("CREATE TABLE t(v); INSERT INTO t VALUES(0)")
            .unwrap();
        let mut journal = a.prepare("PRAGMA journal_mode").unwrap();
        assert!(matches!(journal.step().unwrap(), StepResult::Row));
        a.execute("UPDATE t SET v=v+1").unwrap();
        mako_kv::runtime::drop_next_commit_reply();
        assert!(journal.step().is_err());
        let error = a.last_storage_error().expect("original commit error");
        assert_eq!(error.kind(), mako_kv::ErrorKind::UnknownCommit);
        let original = error.transaction_id().unwrap();
        assert_eq!(db.resolve(original).unwrap(), Outcome::Commit);
        drop(journal);
        assert!(a.execute("UPDATE t SET v=v+1").is_err());
        assert_eq!(db.resolve(original).unwrap(), Outcome::Commit);
        assert_eq!(
            query(&db.connect().unwrap(), "SELECT v FROM t"),
            vec![vec![json!(1)]]
        );
    }
}
