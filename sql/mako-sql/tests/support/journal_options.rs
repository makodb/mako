use super::*;
use mako_sql::JournalPolicy;
use turso_core::{connection::TransactionState, StepResult};

fn mode(a: &Connection, sql: &str, expected: &str) {
    assert_eq!(query(a, sql), vec![vec![json!(expected)]], "{sql}");
}
fn setup(initial: &str) -> (Database, Connection) {
    setup_in(Arc::new(support::Cluster::new_sql()), [7; 16], initial)
}
fn setup_in(
    cluster: Arc<support::Cluster>,
    namespace: [u8; 16],
    initial: &str,
) -> (Database, Connection) {
    let db = Database::new(cluster, 1, namespace);
    db.initialize_with_policy(if initial == "wal" {
        JournalPolicy::Wal
    } else {
        JournalPolicy::Rollback
    })
    .unwrap();
    let a = db.connect().unwrap();
    a.execute("CREATE TABLE t(v); INSERT INTO t VALUES(1),(10)")
        .unwrap();
    if initial == "off" {
        mode(&a, "PRAGMA journal_mode=OFF", "off");
    }
    (db, a)
}

fn request_matrix(initial: &str) {
    let cluster = Arc::new(support::Cluster::new_sql());
    // Independent SQLite 3.50.4 expectations are also asserted by the C oracle.
    let requests = [
        ("off", Some("off")),
        ("o", Some("off")),
        ("OFF", Some("off")),
        ("", Some("delete")),
        ("d", Some("delete")),
        ("p", Some("persist")),
        ("t", Some("truncate")),
        ("m", Some("memory")),
        ("w", Some("wal")),
        ("wa", Some("wal")),
        ("mvcc", None),
        ("experimental_mvcc", None),
        ("wal2", None),
        ("unknown", None),
        ("offx", None),
        (" off", None),
    ];
    for active in 0..4 {
        for (request_index, (request, target)) in requests.into_iter().enumerate() {
            eprintln!("journal matrix: initial={initial} active={active} request_index={request_index} request={request:?}");
            // Fresh logical databases share one long-lived Mako runtime.
            let namespace = ((active * requests.len() + request_index) as u128).to_be_bytes();
            let (_db, a) = setup_in(cluster.clone(), namespace, initial);
            match active {
                1 => a.execute("BEGIN").unwrap(),
                2 => a.execute("BEGIN IMMEDIATE").unwrap(),
                3 => a.execute("BEGIN IMMEDIATE; UPDATE t SET v=v+1").unwrap(),
                _ => (),
            }
            let changes_class = target.is_some_and(|t| (t == "wal") != (initial == "wal"));
            let guarded = changes_class && matches!(active, 1 | 2);
            let sql = format!("PRAGMA journal_mode='{request}'");
            let expected = if !guarded && active != 3 {
                target.unwrap_or(initial)
            } else {
                initial
            };
            if guarded {
                let error = a.execute(&sql).unwrap_err();
                assert_eq!(error.sqlite_result_code(), 1, "{initial} {active} {sql}");
                assert!(error.to_string().contains(if initial == "wal" {
                    "cannot change out of wal mode from within a transaction"
                } else {
                    "cannot change into wal mode from within a transaction"
                }));
            } else {
                mode(&a, &sql, expected);
            }
            mode(&a, "PRAGMA journal_mode", expected);
            assert_eq!(a.get_auto_commit(), active == 0);
            assert_eq!(
                a.get_tx_state(),
                if active >= 2 {
                    TransactionState::Write {
                        schema_did_change: false,
                    }
                } else {
                    TransactionState::None
                }
            );
            if active != 0 {
                a.execute("COMMIT").unwrap();
            }
            assert_eq!(
                query(&a, "SELECT sum(v) FROM t"),
                vec![vec![json!(if active == 3 { 13 } else { 11 })]]
            );
        }
    }
}

#[test]
fn sql_journal_requests_match_sqlite_from_delete() {
    request_matrix("delete");
}
#[test]
fn sql_journal_requests_match_sqlite_from_wal() {
    request_matrix("wal");
}
#[test]
fn sql_journal_requests_match_sqlite_from_off() {
    request_matrix("off");
}

#[test]
fn sql_numeric_journal_requests_query_without_evaluating_or_changing_state() {
    for initial in ["delete", "wal", "off"] {
        for active in 0..4 {
            let (_db, a) = setup(initial);
            match active {
                1 => a.execute("BEGIN").unwrap(),
                2 => a.execute("BEGIN IMMEDIATE").unwrap(),
                3 => a.execute("BEGIN IMMEDIATE; UPDATE t SET v=v+1").unwrap(),
                _ => (),
            }
            let state = a.get_tx_state();
            for request in [
                "0", "1", "-1", "+2", "1.5", "0x1", "1e9999", "-1e9999", "ON", "TRUE",
            ] {
                for sql in [
                    format!("PRAGMA journal_mode={request}"),
                    format!("PRAGMA main.journal_mode({request})"),
                ] {
                    mode(&a, &sql, initial);
                    assert_eq!(a.get_auto_commit(), active == 0);
                    assert_eq!(a.get_tx_state(), state);
                }
            }
            if active != 0 {
                a.execute("COMMIT").unwrap();
            }
            assert_eq!(
                query(&a, "SELECT sum(v) FROM t"),
                vec![vec![json!(if active == 3 { 13 } else { 11 })]]
            );
        }
    }
}

#[test]
fn sql_off_header_transition_obeys_completion_undo_and_cache_lifetime() {
    for wal in [false, true] {
        for finish in ["done", "reset", "drop", "rollback", "interrupt"] {
            let (db, a) = setup(if wal { "wal" } else { "off" });
            let target = if wal { "off" } else { "wal" };
            let mut s = a.prepare(format!("PRAGMA journal_mode={target}")).unwrap();
            assert!(matches!(s.step().unwrap(), StepResult::Row));
            assert_eq!(s.row().unwrap().get::<String>(0).unwrap(), target);
            assert!(a.get_auto_commit() && a.is_in_write_tx());
            let b = db.connect().unwrap();
            assert_eq!(
                b.execute("SELECT * FROM t")
                    .unwrap_err()
                    .sqlite_result_code(),
                5
            );
            match finish {
                "done" => assert!(matches!(s.step().unwrap(), StepResult::Done)),
                "reset" => s.reset().unwrap(),
                "rollback" => {
                    a.execute("BEGIN; ROLLBACK").unwrap();
                    s.reset().unwrap();
                }
                "interrupt" => {
                    a.interrupt();
                    assert!(matches!(s.step().unwrap(), StepResult::Interrupt));
                }
                _ => (),
            }
            drop(s);
            assert!(a.get_auto_commit());
            assert_eq!(a.get_tx_state(), TransactionState::None);
            mode(&a, "PRAGMA journal_mode", target);
            let undone = matches!(finish, "rollback" | "interrupt");
            let committed_wal = if undone { wal } else { !wal };
            mode(
                &b,
                "PRAGMA journal_mode",
                if committed_wal { "wal" } else { "delete" },
            );
            assert_eq!(query(&a, "SELECT sum(v) FROM t"), vec![vec![json!(11)]]);
            mode(
                &a,
                "PRAGMA journal_mode",
                if committed_wal {
                    "wal"
                } else if undone {
                    "delete"
                } else {
                    "off"
                },
            );
        }
    }
}

#[test]
fn sql_off_is_local_and_keeps_ddl_indexes_and_commit_exclusion() {
    let (db, a) = setup("off");
    let b = db.connect().unwrap();
    mode(&b, "PRAGMA journal_mode", "delete");
    a.execute("CREATE INDEX i ON t(v); INSERT INTO t VALUES(20); UPDATE t SET v=2 WHERE v=1; DELETE FROM t WHERE v=10; ALTER TABLE t ADD COLUMN extra; BEGIN IMMEDIATE; INSERT INTO t VALUES(30,7); COMMIT").unwrap();
    assert_eq!(
        query(&b, "SELECT sum(v) FROM t INDEXED BY i"),
        vec![vec![json!(52)]]
    );
    let mut reader = b.prepare("SELECT * FROM t").unwrap();
    assert!(matches!(reader.step().unwrap(), StepResult::Row));
    a.execute("BEGIN IMMEDIATE; UPDATE t SET extra=9 WHERE v=2")
        .unwrap();
    assert_eq!(a.execute("COMMIT").unwrap_err().sqlite_result_code(), 5);
    assert!(!a.get_auto_commit());
    drop(reader);
    a.execute("COMMIT").unwrap();
    assert_eq!(
        query(&b, "SELECT extra FROM t WHERE v=2"),
        vec![vec![json!(9)]]
    );
    drop(a);
    let a = db.connect().unwrap();
    mode(&a, "PRAGMA journal_mode", "delete");
    assert_eq!(query(&a, "SELECT count(*) FROM t"), vec![vec![json!(3)]]);
}

#[test]
fn sql_off_preserves_mako_atomicity_for_undefined_sqlite_rollback_paths() {
    // SQLite documents OFF user-write rollback and constraint failure as
    // undefined. Mako must retain its own transaction and recovery guarantees.
    let (db, a) = setup("off");
    a.execute("CREATE UNIQUE INDEX i ON t(v); BEGIN; INSERT INTO t VALUES(20); SAVEPOINT s; UPDATE t SET v=2 WHERE v=1; CREATE TABLE transient(v)").unwrap();
    assert_eq!(
        a.execute("INSERT INTO t VALUES(30),(20)")
            .unwrap_err()
            .sqlite_result_code(),
        19
    );
    assert!(!a.get_auto_commit());
    assert_eq!(
        query(&a, "SELECT v FROM t ORDER BY v"),
        vec![vec![json!(2)], vec![json!(10)], vec![json!(20)]]
    );
    a.execute("ROLLBACK TO s; RELEASE s").unwrap();
    assert_eq!(
        query(
            &a,
            "SELECT count(*) FROM sqlite_schema WHERE name='transient'"
        ),
        vec![vec![json!(0)]]
    );
    mode(&a, "PRAGMA journal_mode='w'", "off");
    a.execute("COMMIT; BEGIN; UPDATE t SET v=99 WHERE v=1; ROLLBACK")
        .unwrap();
    mode(&a, "PRAGMA journal_mode", "off");
    let b = db.connect().unwrap();
    mode(&b, "PRAGMA journal_mode", "delete");
    assert_eq!(
        query(&b, "SELECT v FROM t INDEXED BY i ORDER BY v"),
        vec![vec![json!(1)], vec![json!(10)], vec![json!(20)]]
    );
}
