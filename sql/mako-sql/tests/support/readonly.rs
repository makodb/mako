use super::*;
use mako_sql::JournalPolicy;
use turso_core::connection::TransactionState;

fn setup(policy: JournalPolicy) -> Database {
    let db = Database::new(Arc::new(support::Cluster::new_sql()), 1, [7; 16]);
    db.initialize_with_policy(policy).unwrap();
    db.connect()
        .unwrap()
        .execute(
            "CREATE TABLE t(id INTEGER PRIMARY KEY, v INTEGER); \
         CREATE INDEX t_v ON t(v); INSERT INTO t VALUES(1,10)",
        )
        .unwrap();
    db
}

fn readonly_error(connection: &Connection, sql: &str) {
    let error = connection.execute(sql).unwrap_err();
    assert_eq!(error.sqlite_extended_result_code(), 8, "{sql}: {error:?}");
    assert!(connection.is_readonly(0));
}

fn writes(policy: JournalPolicy) {
    let db = setup(policy);
    let ro = db.connect_readonly().unwrap();
    assert!(ro.is_readonly(0));
    ro.execute("PRAGMA query_only=ON; PRAGMA query_only=OFF")
        .unwrap();
    for sql in [
        "INSERT INTO t VALUES(2,20)",
        "INSERT INTO t VALUES(2,20) RETURNING id",
        "UPDATE t SET v=v+1",
        "UPDATE t SET v=v+1 WHERE id=999",
        "DELETE FROM t WHERE id=999",
        "CREATE TABLE new_table(v)",
        "CREATE INDEX new_index ON t(id,v)",
        "ALTER TABLE t ADD COLUMN extra",
        "DROP INDEX t_v",
        "DROP TABLE t",
        "PRAGMA user_version=9",
        "PRAGMA application_id=9",
    ] {
        readonly_error(&ro, sql);
        assert!(ro.get_auto_commit(), "{sql}");
    }
    assert_eq!(
        query(&ro, "SELECT id,v FROM t"),
        vec![vec![json!(1), json!(10)]]
    );
    assert_eq!(query(&ro, "PRAGMA user_version"), vec![vec![json!(0)]]);
    ro.execute("BEGIN; SAVEPOINT s; SELECT * FROM t").unwrap();
    readonly_error(&ro, "UPDATE t SET v=100");
    assert!(!ro.get_auto_commit());
    ro.execute("ROLLBACK TO s; RELEASE s; COMMIT").unwrap();
    let writer = db.connect().unwrap();
    assert!(!writer.is_readonly(0));
    writer.execute("UPDATE t SET v=11").unwrap();
    assert_eq!(query(&ro, "SELECT v FROM t"), vec![vec![json!(11)]]);
}

fn reservations(policy: JournalPolicy) {
    let db = setup(policy);
    let mut value = 10;
    for mode in ["DEFERRED", "IMMEDIATE", "EXCLUSIVE"] {
        for read in [false, true] {
            let ro = db.connect_readonly().unwrap();
            let writer = db.connect().unwrap();
            ro.execute(format!("BEGIN {mode}")).unwrap();
            assert_eq!(
                ro.get_tx_state(),
                if mode == "DEFERRED" {
                    TransactionState::None
                } else {
                    TransactionState::Read
                }
            );
            if read {
                assert_eq!(query(&ro, "SELECT v FROM t"), vec![vec![json!(value)]]);
            }
            writer
                .execute("BEGIN IMMEDIATE; UPDATE t SET v=v+1")
                .unwrap();
            let captured = read || mode != "DEFERRED";
            if policy == JournalPolicy::Rollback && captured {
                let error = writer.execute("COMMIT").unwrap_err();
                assert_eq!(error.sqlite_extended_result_code(), 5);
                assert!(!writer.get_auto_commit());
                assert_eq!(query(&ro, "SELECT v FROM t"), vec![vec![json!(value)]]);
                ro.execute("COMMIT").unwrap();
                writer.execute("COMMIT").unwrap();
            } else {
                writer.execute("COMMIT").unwrap();
                let expected = if captured { value } else { value + 1 };
                assert_eq!(query(&ro, "SELECT v FROM t"), vec![vec![json!(expected)]]);
                ro.execute("COMMIT").unwrap();
            }
            value += 1;
            assert_eq!(query(&ro, "SELECT v FROM t"), vec![vec![json!(value)]]);
        }
    }
}

#[test]
fn sql_readonly_wal_rejects_mutations_after_query_only_is_disabled() {
    writes(JournalPolicy::Wal);
}
#[test]
fn sql_readonly_rollback_rejects_mutations_after_query_only_is_disabled() {
    writes(JournalPolicy::Rollback);
}
#[test]
fn sql_readonly_wal_reserved_modes_capture_read_views_without_writer_reservation() {
    reservations(JournalPolicy::Wal);
}
#[test]
fn sql_readonly_rollback_reserved_modes_capture_read_views_without_writer_reservation() {
    reservations(JournalPolicy::Rollback);
}

fn cursors(policy: JournalPolicy) {
    use std::num::NonZeroUsize;
    use turso_core::StepResult;
    let db = setup(policy);
    for (i, finish) in ["done", "reset", "drop"].iter().enumerate() {
        let ro = db.connect_readonly().unwrap();
        let writer = db.connect().unwrap();
        let mut read = ro.prepare("SELECT v FROM t WHERE id=?1").unwrap();
        read.bind_at(
            NonZeroUsize::new(1).unwrap(),
            mako_sql::Value::Numeric(mako_sql::Numeric::Integer(1)),
        )
        .unwrap();
        assert!(matches!(read.step().unwrap(), StepResult::Row));
        assert_eq!(read.row().unwrap().get::<i64>(0).unwrap(), 10 + i as i64);
        let mut refused = ro.prepare("UPDATE t SET v=?1").unwrap();
        refused
            .bind_at(
                NonZeroUsize::new(1).unwrap(),
                mako_sql::Value::Numeric(mako_sql::Numeric::Integer(99)),
            )
            .unwrap();
        assert_eq!(refused.step().unwrap_err().sqlite_extended_result_code(), 8);
        drop(refused);
        assert_eq!(ro.get_tx_state(), TransactionState::Read);
        writer
            .execute("BEGIN IMMEDIATE; UPDATE t SET v=v+1")
            .unwrap();
        if policy == JournalPolicy::Rollback {
            assert_eq!(
                writer
                    .execute("COMMIT")
                    .unwrap_err()
                    .sqlite_extended_result_code(),
                5
            );
        } else {
            writer.execute("COMMIT").unwrap();
        }
        // A failed statement must not invalidate a row already returned by a reader.
        assert_eq!(read.row().unwrap().get::<i64>(0).unwrap(), 10 + i as i64);
        match *finish {
            "done" => assert!(matches!(read.step().unwrap(), StepResult::Done)),
            "reset" => read.reset().unwrap(),
            _ => (),
        }
        drop(read);
        assert_eq!(ro.get_tx_state(), TransactionState::None);
        if policy == JournalPolicy::Rollback {
            writer.execute("COMMIT").unwrap();
        }
        assert_eq!(query(&ro, "SELECT v FROM t"), vec![vec![json!(11 + i)]]);
        drop(ro);
        assert_eq!(
            query(&db.connect_readonly().unwrap(), "SELECT v FROM t"),
            vec![vec![json!(11 + i)]]
        );
    }
}
#[test]
fn sql_readonly_wal_cursor_release_and_failed_bound_write_preserve_readers() {
    cursors(JournalPolicy::Wal);
}
#[test]
fn sql_readonly_rollback_cursor_release_and_failed_bound_write_preserve_readers() {
    cursors(JournalPolicy::Rollback);
}

fn journal(policy: JournalPolicy) {
    let db = setup(policy);
    let ro = db.connect_readonly().unwrap();
    let initial = if policy == JournalPolicy::Wal {
        "wal"
    } else {
        "delete"
    };
    assert_eq!(
        query(&ro, "PRAGMA journal_mode"),
        vec![vec![json!(initial)]]
    );
    assert_eq!(
        query(&ro, &format!("PRAGMA journal_mode={initial}")),
        vec![vec![json!(initial)]]
    );
    if policy == JournalPolicy::Rollback {
        for variant in ["truncate", "persist", "memory", "off", "delete"] {
            assert_eq!(
                query(&ro, &format!("PRAGMA journal_mode={variant}")),
                vec![vec![json!(variant)]]
            );
        }
    }
    let target = if policy == JournalPolicy::Wal {
        "delete"
    } else {
        "wal"
    };
    // Logical permission rejection has no file lock IOERR equivalent. This
    // checks Mako's documented code, not SQLite file-lock error parity.
    readonly_error(&ro, &format!("PRAGMA journal_mode={target}"));
    assert!(ro.get_auto_commit());
    assert_eq!(ro.get_tx_state(), TransactionState::None);
    assert_eq!(
        query(&ro, "PRAGMA journal_mode"),
        vec![vec![json!(initial)]]
    );
    let writable = db.connect().unwrap();
    writable.execute("UPDATE t SET v=v+1").unwrap();
    drop(ro);
    assert_eq!(
        query(&writable, &format!("PRAGMA journal_mode={target}")),
        vec![vec![json!(target)]]
    );
    assert_eq!(
        query(&db.connect_readonly().unwrap(), "SELECT v FROM t"),
        vec![vec![json!(11)]]
    );
}
#[test]
fn sql_readonly_wal_journal_refusal_releases_candidate_and_keeps_header() {
    journal(JournalPolicy::Wal);
}
#[test]
fn sql_readonly_rollback_journal_refusal_releases_candidate_and_keeps_header() {
    journal(JournalPolicy::Rollback);
}
