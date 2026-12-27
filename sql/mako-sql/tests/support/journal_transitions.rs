use super::*;
use mako_sql::JournalPolicy;
use turso_core::connection::TransactionState;
use turso_core::StepResult;

fn setup(wal: bool) -> (Database, Connection) {
    let db = Database::new(Arc::new(support::Cluster::new_sql()), 1, [7; 16]);
    db.initialize_with_policy(if wal {
        JournalPolicy::Wal
    } else {
        JournalPolicy::Rollback
    })
    .unwrap();
    let a = db.connect().unwrap();
    a.execute("CREATE TABLE t(v); INSERT INTO t VALUES(1),(10)")
        .unwrap();
    (db, a)
}
fn change(wal: bool) -> &'static str {
    if wal {
        "PRAGMA journal_mode=DELETE"
    } else {
        "PRAGMA journal_mode=WAL"
    }
}
fn mode(wal: bool) -> &'static str {
    if wal {
        "wal"
    } else {
        "delete"
    }
}
fn assert_mode(a: &Connection, sql: &str, expected: &str) {
    assert_eq!(query(a, sql), vec![vec![json!(expected)]], "{sql}");
}

#[test]
fn sql_journal_transition_distinguishes_idle_membership_from_open_connections() {
    for wal in [false, true] {
        for access in [
            "open",
            "pragma",
            "literal",
            "table",
            "prepare",
            "transaction",
        ] {
            let (db, a) = setup(wal);
            let b = db.connect().unwrap();
            let prepared = if access == "prepare" {
                Some(b.prepare("SELECT * FROM t").unwrap())
            } else {
                None
            };
            match access {
                "pragma" => assert_mode(&b, "PRAGMA journal_mode", mode(wal)),
                "literal" => {
                    b.execute("SELECT 1").unwrap();
                }
                "table" => {
                    b.execute("SELECT * FROM t").unwrap();
                }
                "transaction" => {
                    b.execute("BEGIN; SELECT * FROM t").unwrap();
                }
                _ => (),
            }
            if (wal && access != "open") || access == "transaction" {
                assert_eq!(
                    a.execute(change(wal)).unwrap_err().sqlite_result_code(),
                    5,
                    "{wal} {access}"
                );
            } else {
                assert_mode(&a, change(wal), mode(!wal));
            }
            assert!(a.get_auto_commit());
            assert_eq!(a.get_tx_state(), TransactionState::None);
            // A refused candidate must release every acquired gate.
            let c = db.connect().unwrap();
            assert_eq!(query(&c, "SELECT sum(v) FROM t"), vec![vec![json!(11)]]);
            drop(c);
            drop(prepared);
            if !b.get_auto_commit() {
                b.execute("ROLLBACK").unwrap();
            }
            drop(b);
            assert_mode(&a, change(wal), mode(!wal));
            let b = db.connect().unwrap();
            assert_mode(&b, "PRAGMA journal_mode", mode(!wal));
        }
    }
}

#[test]
fn sql_journal_transition_refreshes_idle_rollback_policy_on_storage_access() {
    let (db, a) = setup(false);
    let b = db.connect().unwrap();
    b.execute("SELECT * FROM t").unwrap();
    assert_mode(&a, change(false), "wal");
    assert_mode(&b, "PRAGMA journal_mode", "delete");
    b.execute("SELECT * FROM t").unwrap();
    assert_mode(&b, "PRAGMA journal_mode", "wal");
    assert_eq!(a.execute(change(true)).unwrap_err().sqlite_result_code(), 5);
    drop(b);
    assert_mode(&a, change(true), "delete");
}

#[test]
fn sql_journal_transition_guard_preserves_dirty_precedence_and_literal_exception() {
    let states = [
        "none",
        "begin",
        "read_tx",
        "reserved",
        "dirty",
        "savepoint",
        "read",
        "returning",
        "prepared",
        "literal",
        "unchanged_returning",
        "journal",
        "modified_journal",
    ];
    for wal in [false, true] {
        for current in states {
            let (_db, a) = setup(wal);
            match current {
                "begin" => {
                    a.execute("BEGIN").unwrap();
                }
                "read_tx" => {
                    a.execute("BEGIN; SELECT * FROM t").unwrap();
                }
                "reserved" => {
                    a.execute("BEGIN IMMEDIATE").unwrap();
                }
                "dirty" => {
                    a.execute("BEGIN IMMEDIATE; UPDATE t SET v=2").unwrap();
                }
                "savepoint" => {
                    a.execute("SAVEPOINT s; SELECT * FROM t").unwrap();
                }
                _ => (),
            }
            let sql = match current {
                "read" | "prepared" => Some("SELECT * FROM t"),
                "returning" => Some("UPDATE t SET v=2 RETURNING v"),
                "literal" => Some("SELECT 1"),
                "unchanged_returning" => Some("UPDATE t SET v=v RETURNING v"),
                "journal" | "modified_journal" => Some("PRAGMA journal_mode"),
                _ => None,
            };
            let mut live = sql.map(|sql| a.prepare(sql).unwrap());
            if current != "prepared" {
                if let Some(s) = &mut live {
                    assert!(matches!(s.step().unwrap(), StepResult::Row));
                }
            }
            if current == "modified_journal" {
                a.execute("INSERT INTO t VALUES(2)").unwrap();
            }
            let auto = a.get_auto_commit();
            let tx = a.get_tx_state();
            let dirty = matches!(current, "dirty" | "returning" | "modified_journal");
            let allowed = matches!(current, "none" | "prepared" | "literal");
            if dirty || allowed {
                assert_mode(&a, change(wal), mode(if dirty { wal } else { !wal }));
            } else {
                let e = a.execute(change(wal)).unwrap_err();
                assert_eq!(e.sqlite_result_code(), 1, "{wal} {current}: {e}");
                assert!(
                    e.to_string().contains(if wal {
                        "cannot change out of wal mode from within a transaction"
                    } else {
                        "cannot change into wal mode from within a transaction"
                    }),
                    "{e}"
                );
            }
            assert_eq!(a.get_auto_commit(), auto);
            assert_eq!(a.get_tx_state(), tx, "{wal} {current}");
            drop(live);
            if !a.get_auto_commit() {
                a.execute("ROLLBACK").unwrap();
            }
            assert_mode(&a, change(wal), mode(!wal));
        }
    }
}

#[test]
fn sql_journal_transition_row_owns_header_and_joined_writes_until_completion() {
    for wal in [false, true] {
        for finish in ["done", "reset", "drop"] {
            let (db, a) = setup(wal);
            let mut s = a.prepare(change(wal)).unwrap();
            assert!(matches!(s.step().unwrap(), StepResult::Row));
            assert_eq!(s.row().unwrap().get::<String>(0).unwrap(), mode(!wal));
            assert!(a.get_auto_commit() && a.is_in_write_tx());
            // Opening alone must not acquire storage or engage WAL membership.
            let b = db.connect().unwrap();
            for sql in ["PRAGMA journal_mode", "SELECT * FROM t"] {
                assert_eq!(b.execute(sql).unwrap_err().sqlite_result_code(), 5);
            }
            assert_mode(&a, "PRAGMA journal_mode", mode(!wal));
            a.execute("INSERT INTO t VALUES(2)").unwrap();
            assert_eq!(
                b.execute("SELECT * FROM t")
                    .unwrap_err()
                    .sqlite_result_code(),
                5
            );
            match finish {
                "done" => assert!(matches!(s.step().unwrap(), StepResult::Done)),
                "reset" => {
                    s.reset().unwrap();
                }
                _ => (),
            }
            drop(s);
            assert!(a.get_auto_commit());
            assert_eq!(a.get_tx_state(), TransactionState::None);
            assert_mode(&b, "PRAGMA journal_mode", mode(!wal));
            assert_eq!(query(&b, "SELECT sum(v) FROM t"), vec![vec![json!(13)]]);
        }
    }
}

#[test]
fn sql_journal_transition_preparation_and_joined_cursors_do_not_reengage_wal() {
    for wal in [false, true] {
        for (sql, step) in [
            ("PRAGMA journal_mode", false),
            ("SELECT 1", false),
            ("SELECT * FROM t", false),
            ("SELECT 1", true),
            ("SELECT * FROM t", true),
        ] {
            let (db, a) = setup(wal);
            assert_mode(&a, change(wal), mode(!wal));
            let mut s = a.prepare(sql).unwrap();
            if step {
                assert!(matches!(s.step().unwrap(), StepResult::Row));
            }
            let table = step && sql == "SELECT * FROM t";
            assert_eq!(
                a.get_tx_state(),
                if table {
                    TransactionState::Read
                } else {
                    TransactionState::None
                }
            );
            let b = db.connect().unwrap();
            if table {
                assert_eq!(b.execute(change(!wal)).unwrap_err().sqlite_result_code(), 5);
            } else {
                assert_mode(&b, change(!wal), mode(wal));
            }
            drop(s);
            if table && !wal {
                assert_eq!(b.execute(change(!wal)).unwrap_err().sqlite_result_code(), 5);
            } else {
                assert_mode(&b, change(!wal), mode(wal));
            }
            drop(a);
            assert_mode(&b, change(!wal), mode(wal));
        }
        let (db, a) = setup(wal);
        let mut transition = a.prepare(change(wal)).unwrap();
        assert!(matches!(transition.step().unwrap(), StepResult::Row));
        let mut reader = a.prepare("SELECT * FROM t").unwrap();
        assert!(matches!(reader.step().unwrap(), StepResult::Row));
        drop(transition);
        assert_eq!(a.get_tx_state(), TransactionState::Read);
        let b = db.connect().unwrap();
        assert_eq!(b.execute(change(!wal)).unwrap_err().sqlite_result_code(), 5);
        drop(reader);
        assert_mode(&b, change(!wal), mode(wal));
    }
}

#[test]
fn sql_journal_transition_undo_preserves_cache_until_storage_refresh() {
    for wal in [false, true] {
        for undo in ["interrupt", "rollback_done", "rollback_drop"] {
            let (db, a) = setup(wal);
            let mut s = a.prepare(change(wal)).unwrap();
            assert!(matches!(s.step().unwrap(), StepResult::Row));
            a.execute("INSERT INTO t VALUES(2)").unwrap();
            if undo == "interrupt" {
                a.interrupt();
                assert!(matches!(s.step().unwrap(), StepResult::Interrupt));
            } else {
                a.execute("BEGIN; ROLLBACK").unwrap();
                if undo == "rollback_done" {
                    assert!(matches!(s.step().unwrap(), StepResult::Done));
                }
            }
            drop(s);
            assert!(a.get_auto_commit());
            assert_eq!(a.get_tx_state(), TransactionState::None);
            assert_mode(&a, "PRAGMA journal_mode", mode(!wal));
            let b = db.connect().unwrap();
            assert_mode(&b, "PRAGMA journal_mode", mode(wal));
            assert_eq!(query(&b, "SELECT sum(v) FROM t"), vec![vec![json!(11)]]);
            drop(b);
            assert_eq!(query(&a, "SELECT sum(v) FROM t"), vec![vec![json!(11)]]);
            assert_mode(&a, "PRAGMA journal_mode", mode(wal));
        }
    }
}

#[test]
fn sql_journal_transition_completion_disengages_membership_after_commit_or_undo() {
    for wal in [false, true] {
        for finish in ["done", "rollback", "interrupt"] {
            for writes in [false, true] {
                let (db, a) = setup(wal);
                let mut s = a.prepare(change(wal)).unwrap();
                assert!(matches!(s.step().unwrap(), StepResult::Row));
                if writes {
                    a.execute("INSERT INTO t VALUES(2)").unwrap();
                }
                match finish {
                    "done" => assert!(matches!(s.step().unwrap(), StepResult::Done)),
                    "rollback" => {
                        a.execute("BEGIN; ROLLBACK").unwrap();
                    }
                    "interrupt" => {
                        a.interrupt();
                        assert!(matches!(s.step().unwrap(), StepResult::Interrupt));
                    }
                    _ => unreachable!(),
                }
                drop(s);
                assert_mode(&a, "PRAGMA journal_mode", mode(!wal));
                let global_wal = if finish == "done" { !wal } else { wal };
                let b = db.connect().unwrap();
                assert_mode(&b, "PRAGMA journal_mode", mode(global_wal));
                assert_mode(&b, change(global_wal), mode(!global_wal));
                if !global_wal {
                    assert_mode(&b, change(true), "delete");
                }
                assert_eq!(
                    query(&b, "SELECT count(*) FROM t"),
                    vec![vec![json!(if finish == "done" && writes { 3 } else { 2 })]]
                );
            }
        }
    }
}

#[test]
fn sql_journal_transition_cached_disagreement_distinguishes_unchanged_and_read() {
    for wal in [false, true] {
        for same in [false, true] {
            let (db, a) = setup(wal);
            let mut s = a.prepare(change(wal)).unwrap();
            assert!(matches!(s.step().unwrap(), StepResult::Row));
            a.execute("BEGIN; ROLLBACK").unwrap();
            drop(s);
            let request = if same { change(wal) } else { change(!wal) };
            let mut s = a.prepare(request).unwrap();
            assert!(matches!(s.step().unwrap(), StepResult::Row));
            assert_eq!(s.row().unwrap().get::<String>(0).unwrap(), mode(wal ^ same));
            assert!(a.get_auto_commit());
            assert_eq!(
                a.get_tx_state(),
                if same {
                    TransactionState::None
                } else {
                    TransactionState::Read
                }
            );
            drop(s);
            let b = db.connect().unwrap();
            if wal && !same {
                assert_eq!(b.execute(change(wal)).unwrap_err().sqlite_result_code(), 5);
            } else {
                assert_mode(&b, change(wal), mode(!wal));
            }
        }
    }
}

#[test]
fn sql_journal_transition_refusal_keeps_original_wal_membership() {
    let (db, a) = setup(true);
    let b = db.connect().unwrap();
    assert_mode(&b, "PRAGMA journal_mode", "wal");
    assert_eq!(a.execute(change(true)).unwrap_err().sqlite_result_code(), 5);
    drop(b);
    let b = db.connect().unwrap();
    assert_eq!(b.execute(change(true)).unwrap_err().sqlite_result_code(), 5);
    drop(a);
    assert_mode(&b, change(true), "delete");
}

#[test]
fn sql_journal_transition_cached_correction_obeys_guards_and_resets_variants() {
    for wal in [false, true] {
        for active in ["none", "begin", "literal", "journal"] {
            let (_db, a) = setup(wal);
            let mut s = a.prepare(change(wal)).unwrap();
            assert!(matches!(s.step().unwrap(), StepResult::Row));
            a.execute("BEGIN; ROLLBACK").unwrap();
            drop(s);
            if active == "begin" {
                a.execute("BEGIN").unwrap();
            }
            let mut live = match active {
                "literal" => Some(a.prepare("SELECT 1").unwrap()),
                "journal" => Some(a.prepare("PRAGMA journal_mode").unwrap()),
                _ => None,
            };
            if let Some(s) = &mut live {
                assert!(matches!(s.step().unwrap(), StepResult::Row));
            }
            if matches!(active, "begin" | "journal") {
                let e = a.execute(change(!wal)).unwrap_err();
                assert_eq!(e.sqlite_result_code(), 1);
                assert!(e.to_string().contains(if wal {
                    "cannot change into wal mode from within a transaction"
                } else {
                    "cannot change out of wal mode from within a transaction"
                }));
            } else {
                assert_mode(&a, change(!wal), mode(wal));
            }
            assert_eq!(a.get_tx_state(), TransactionState::None);
            assert_eq!(a.get_auto_commit(), active != "begin");
            drop(live);
            if !a.get_auto_commit() {
                a.execute("ROLLBACK").unwrap();
            }
        }
    }
    for variant in ["delete", "truncate", "persist", "memory"] {
        let (_db, a) = setup(false);
        assert_mode(&a, &format!("PRAGMA journal_mode={variant}"), variant);
        let mut s = a.prepare(change(false)).unwrap();
        assert!(matches!(s.step().unwrap(), StepResult::Row));
        a.execute("BEGIN; ROLLBACK").unwrap();
        drop(s);
        assert_mode(&a, "PRAGMA journal_mode", "wal");
        assert_eq!(query(&a, "SELECT sum(v) FROM t"), vec![vec![json!(11)]]);
        assert_mode(&a, "PRAGMA journal_mode", "delete");
    }
}

#[cfg(feature = "test-hooks")]
#[test]
fn sql_journal_transition_lost_commit_keeps_header_and_rows_under_one_original_outcome() {
    for wal in [false, true] {
        let (db, a) = setup(wal);
        let mut s = a.prepare(change(wal)).unwrap();
        assert!(matches!(s.step().unwrap(), StepResult::Row));
        a.execute("INSERT INTO t VALUES(2)").unwrap();
        mako_kv::runtime::drop_next_commit_reply();
        assert!(s.step().is_err());
        let error = a.last_storage_error().unwrap();
        assert_eq!(error.kind(), mako_kv::ErrorKind::UnknownCommit);
        let id = error.transaction_id().unwrap();
        assert_eq!(db.resolve(id).unwrap(), Outcome::Commit);
        drop(s);
        let b = db.connect().unwrap();
        assert_mode(&b, "PRAGMA journal_mode", mode(!wal));
        assert_eq!(query(&b, "SELECT sum(v) FROM t"), vec![vec![json!(13)]]);
        b.execute("INSERT INTO t VALUES(3)").unwrap();
        assert_eq!(db.resolve(id).unwrap(), Outcome::Commit);
        for sql in [
            "PRAGMA journal_mode",
            change(!wal),
            "INSERT INTO t VALUES(99)",
        ] {
            assert!(a.execute(sql).is_err());
        }
        assert_eq!(a.last_storage_error().unwrap().transaction_id(), Some(id));
        assert_eq!(query(&b, "SELECT sum(v) FROM t"), vec![vec![json!(16)]]);
    }
}

#[test]
fn sql_journal_transition_joined_reader_writes_keep_rollback_concurrency() {
    for wal in [false, true] {
        for foreign in [false, true] {
            let (db, a) = setup(wal);
            let mut transition = a.prepare(change(wal)).unwrap();
            assert!(matches!(transition.step().unwrap(), StepResult::Row));
            let mut reader = a.prepare("SELECT * FROM t").unwrap();
            assert!(matches!(reader.step().unwrap(), StepResult::Row));
            drop(transition);
            let b = db.connect().unwrap();
            let mut other = if foreign {
                Some(b.prepare("SELECT * FROM t").unwrap())
            } else {
                None
            };
            if let Some(other) = &mut other {
                assert!(matches!(other.step().unwrap(), StepResult::Row));
            }
            if foreign {
                assert_eq!(
                    a.execute("INSERT INTO t VALUES(2)")
                        .unwrap_err()
                        .sqlite_result_code(),
                    5
                );
            } else {
                a.execute("INSERT INTO t VALUES(2)").unwrap();
            }
            assert_eq!(a.get_tx_state(), TransactionState::Read);
            drop(other);
            drop(reader);
            // A write through the surviving read view still does not engage WAL.
            assert_mode(&b, change(!wal), mode(wal));
            assert_eq!(
                query(&b, "SELECT sum(v) FROM t"),
                vec![vec![json!(if foreign { 11 } else { 13 })]]
            );
        }
    }
}

struct Controlled {
    cluster: std::sync::Mutex<support::Cluster>,
    captures: std::sync::atomic::AtomicUsize,
}
impl Backend for Controlled {
    fn ready(&self) -> bool {
        self.cluster.lock().unwrap().backend.ready()
    }
    fn begin(&self) -> mako_kv::Result<Box<dyn mako_kv::Session>> {
        self.cluster.lock().unwrap().backend.begin()
    }
    fn begin_sql(&self, table: u64) -> mako_kv::Result<Box<dyn mako_kv::Session>> {
        self.cluster.lock().unwrap().backend.begin_sql(table)
    }
    fn begin_sql_scoped(
        &self,
        scope: mako_kv::SqlScope,
    ) -> mako_kv::Result<Box<dyn mako_kv::Session>> {
        self.captures
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.cluster.lock().unwrap().backend.begin_sql_scoped(scope)
    }
    fn read_sql_metadata(
        &self,
        scope: mako_kv::SqlScope,
        key: &[u8],
    ) -> mako_kv::Result<mako_kv::MetadataRead> {
        self.captures
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.cluster
            .lock()
            .unwrap()
            .backend
            .read_sql_metadata(scope, key)
    }
    fn resolve(&self, id: TransactionId) -> mako_kv::Result<Outcome> {
        self.cluster.lock().unwrap().backend.resolve(id)
    }
}

#[test]
fn sql_journal_transition_lost_membership_fences_queries_without_replacement_capture() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let control = Arc::new(Controlled {
        cluster: std::sync::Mutex::new(support::Cluster::new_sql()),
        captures: AtomicUsize::new(0),
    });
    let db = Database::new(control.clone(), 1, [7; 16]);
    db.initialize().unwrap();
    let a = db.connect().unwrap();
    a.execute("CREATE TABLE t(v); INSERT INTO t VALUES(1),(10)")
        .unwrap();
    let before = control.captures.load(Ordering::SeqCst);
    control.cluster.lock().unwrap().restart_peer();
    assert!(a.execute("PRAGMA journal_mode").is_err());
    let id = a.last_storage_error().unwrap().transaction_id().unwrap();
    for sql in [
        "SELECT 1",
        "SELECT * FROM t",
        "INSERT INTO t VALUES(99)",
        change(true),
    ] {
        assert!(a.execute(sql).is_err());
        assert_eq!(a.last_storage_error().unwrap().transaction_id(), Some(id));
        assert_eq!(control.captures.load(Ordering::SeqCst), before);
    }
    let b = db.connect().unwrap();
    assert_mode(&b, "PRAGMA journal_mode", "wal");
    assert_eq!(query(&b, "SELECT sum(v) FROM t"), vec![vec![json!(11)]]);
    drop(a);
    assert_mode(&b, change(true), "delete");
}

#[test]
fn sql_journal_transition_idle_wal_membership_survives_the_lease_interval() {
    let (db, a) = setup(true);
    let b = db.connect().unwrap();
    assert_mode(&b, "PRAGMA journal_mode", "wal");
    std::thread::sleep(std::time::Duration::from_secs(35));
    assert_eq!(a.execute(change(true)).unwrap_err().sqlite_result_code(), 5);
    assert_mode(&b, "PRAGMA journal_mode", "wal");
    drop(b);
    assert_mode(&a, change(true), "delete");
}
