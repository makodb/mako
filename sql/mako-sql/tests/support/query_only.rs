use super::*;
use mako_sql::{JournalPolicy, StepResult};
use turso_core::connection::TransactionState;

#[test]
fn sql_query_only_execution_and_private_writes_wal() {
    execution_and_private_writes(JournalPolicy::Wal);
}

#[test]
fn sql_query_only_execution_and_private_writes_rollback() {
    execution_and_private_writes(JournalPolicy::Rollback);
}

#[test]
fn sql_query_only_preparation_and_reservations_wal() {
    preparation_and_reservations(JournalPolicy::Wal);
}

#[test]
fn sql_query_only_preparation_and_reservations_rollback() {
    preparation_and_reservations(JournalPolicy::Rollback);
}

fn execution_and_private_writes(policy: JournalPolicy) {
    let db = setup(policy);
    let conn = db.connect().unwrap();
    let peer = db.connect().unwrap();
    let mut writer = conn
        .prepare("INSERT INTO t VALUES(1),(2) RETURNING v")
        .unwrap();
    assert!(matches!(writer.step().unwrap(), StepResult::Row));
    assert_eq!(writer.row().unwrap().get::<i64>(0).unwrap(), 1);
    conn.execute("PRAGMA query_only=ON").unwrap();
    assert!(matches!(writer.step().unwrap(), StepResult::Row));
    assert_eq!(writer.row().unwrap().get::<i64>(0).unwrap(), 2);
    assert!(matches!(writer.step().unwrap(), StepResult::Done));
    assert_eq!(query(&peer, "SELECT sum(v) FROM t"), vec![vec![json!(3)]]);
    for sql in [
        "INSERT INTO t VALUES(3)",
        "UPDATE t SET v=4",
        "DELETE FROM t",
        "CREATE TABLE u(v)",
        "CREATE INDEX ui ON t(v)",
        "DROP INDEX tv",
        "ALTER TABLE t ADD COLUMN n",
        "DROP TABLE t",
        "DROP TRIGGER tr",
        "PRAGMA user_version=7",
        "PRAGMA application_id=7",
        "PRAGMA schema_version=7",
    ] {
        let mut statement = conn
            .prepare(sql)
            .unwrap_or_else(|error| panic!("prepare {sql}: {error}"));
        assert_eq!(
            statement.step().unwrap_err().sqlite_extended_result_code(),
            8,
            "{sql}"
        );
        assert!(conn.get_auto_commit(), "{sql}");
        assert_eq!(conn.get_tx_state(), TransactionState::None, "{sql}");
    }
    let mut prepared = conn.prepare("INSERT INTO t VALUES(3)").unwrap();
    conn.execute("PRAGMA query_only=OFF").unwrap();
    assert!(matches!(prepared.step().unwrap(), StepResult::Done));
    conn.execute("BEGIN; INSERT INTO t VALUES(4); SAVEPOINT s; PRAGMA query_only=ON")
        .unwrap();
    let mut blocked = conn.prepare("UPDATE t SET v=99").unwrap();
    assert_eq!(blocked.step().unwrap_err().sqlite_extended_result_code(), 8);
    assert!(!conn.get_auto_commit());
    assert_eq!(
        conn.get_tx_state(),
        TransactionState::Write {
            schema_did_change: false
        }
    );
    blocked.reset().unwrap();
    conn.execute("ROLLBACK TO s; RELEASE s; COMMIT").unwrap();
    assert_eq!(query(&peer, "SELECT sum(v) FROM t"), vec![vec![json!(10)]]);
    assert!(!peer.get_query_only());
    peer.execute("INSERT INTO t VALUES(5)").unwrap();
    assert_eq!(query(&conn, "SELECT sum(v) FROM t"), vec![vec![json!(15)]]);
}

fn preparation_and_reservations(policy: JournalPolicy) {
    let db = setup(policy);
    let conn = db.connect().unwrap();
    let mut getter = conn.prepare("PRAGMA query_only").unwrap();
    let mut on = conn.prepare("PRAGMA query_only=ON").unwrap();
    assert!(conn.get_query_only());
    assert!(matches!(getter.step().unwrap(), StepResult::Row));
    assert_eq!(getter.row().unwrap().get::<i64>(0).unwrap(), 0);
    getter.reset().unwrap();
    let mut off = conn.prepare("PRAGMA query_only=OFF").unwrap();
    assert!(!conn.get_query_only());
    assert!(matches!(on.step().unwrap(), StepResult::Done));
    assert!(!conn.get_query_only());
    assert!(matches!(off.step().unwrap(), StepResult::Done));
    assert!(!conn.get_query_only());
    on.reset().unwrap();
    assert!(matches!(on.step().unwrap(), StepResult::Done));
    assert!(conn.get_query_only());

    for readonly in [false, true] {
        for mode in ["DEFERRED", "IMMEDIATE", "EXCLUSIVE"] {
            let conn = if readonly {
                db.connect_readonly().unwrap()
            } else {
                db.connect().unwrap()
            };
            conn.execute("PRAGMA query_only=ON").unwrap();
            let mut begin = conn.prepare(format!("BEGIN {mode}")).unwrap();
            if mode == "DEFERRED" {
                assert!(matches!(begin.step().unwrap(), StepResult::Done));
                assert!(!conn.get_auto_commit());
                assert_eq!(conn.get_tx_state(), TransactionState::None);
                conn.execute("ROLLBACK").unwrap();
            } else {
                assert_eq!(begin.step().unwrap_err().sqlite_extended_result_code(), 8);
                assert!(conn.get_auto_commit());
                assert_eq!(conn.get_tx_state(), TransactionState::None);
                begin.reset().unwrap();
                conn.execute("PRAGMA query_only=OFF").unwrap();
                assert!(matches!(begin.step().unwrap(), StepResult::Done));
                assert!(!conn.get_auto_commit());
                assert_eq!(
                    conn.get_tx_state(),
                    if readonly {
                        TransactionState::Read
                    } else {
                        TransactionState::Write {
                            schema_did_change: false,
                        }
                    }
                );
                conn.execute("ROLLBACK").unwrap();
            }
        }
    }
}

fn setup(policy: JournalPolicy) -> Database {
    let db = Database::new(Arc::new(support::Cluster::new_sql()), 1, [7; 16]);
    db.initialize_with_policy(policy).unwrap();
    db.connect().unwrap().execute("CREATE TABLE t(v INTEGER UNIQUE); CREATE INDEX tv ON t(v); CREATE TRIGGER tr AFTER INSERT ON t BEGIN SELECT 1; END").unwrap();
    db
}
