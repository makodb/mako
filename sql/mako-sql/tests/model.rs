//! The production SQL adapter and logical trees over a test-only KV provider.
//! Run without native features; no Mako node, native engine, or socket is needed.
#[path = "../../../crates/mako-kv/tests/support/memory_backend.rs"]
mod memory_backend;
use mako_sql::{Connection, Database, Numeric, Value};
use memory_backend::MemoryBackend;
use std::sync::Arc;

#[path = "support/auto_vacuum_model.rs"]
mod auto_vacuum;

#[path = "support/vacuum_model.rs"]
mod vacuum;

#[path = "support/vacuum_into_model.rs"]
mod vacuum_into;

#[path = "support/backup_source_model.rs"]
mod backup_source;

#[path = "support/backup_destination_model.rs"]
mod backup_destination;

fn database() -> (Arc<MemoryBackend>, Database) {
    let backend = Arc::new(MemoryBackend::new([1]));
    let database = Database::new(backend.clone(), 1, [7; 16]);
    database.initialize().unwrap();
    (backend, database)
}
fn integers(conn: &Connection, sql: &str) -> Vec<Vec<i64>> {
    let mut stmt = conn.prepare(sql).unwrap();
    let mut rows = vec![];
    stmt.run_with_row_callback(|row| {
        rows.push(
            row.get_values()
                .map(|value| match value {
                    Value::Numeric(Numeric::Integer(value)) => *value,
                    other => panic!("expected integer from {sql:?}, got {other:?}"),
                })
                .collect(),
        );
        Ok(())
    })
    .unwrap_or_else(|error| {
        panic!(
            "{sql:?}: {error:?}, storage: {:?}",
            conn.last_storage_error()
        )
    });
    rows
}

#[test]
fn tables_indexes_schema_changes_and_reconnect_use_the_production_adapter() {
    let (_, db) = database();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE items(id INTEGER PRIMARY KEY, n INTEGER NOT NULL); CREATE INDEX by_n ON items(n); INSERT INTO items VALUES(1,10),(2,20),(3,30)").unwrap();
    assert_eq!(
        integers(
            &conn,
            "SELECT id FROM items INDEXED BY by_n WHERE n>=20 ORDER BY n DESC"
        ),
        [vec![3], vec![2]]
    );
    conn.execute(
        "ALTER TABLE items ADD COLUMN extra INTEGER DEFAULT 7; ALTER TABLE items RENAME TO renamed",
    )
    .unwrap();
    drop(conn);
    let reopened = db.connect().unwrap();
    assert_eq!(
        integers(&reopened, "SELECT sum(n),sum(extra) FROM renamed"),
        [vec![60, 21]]
    );
    reopened
        .execute("DROP INDEX by_n; DROP TABLE renamed")
        .unwrap();
    assert_eq!(
        integers(
            &reopened,
            "SELECT count(*) FROM sqlite_schema WHERE name IN ('renamed','by_n')"
        ),
        [vec![0]]
    );
}

#[test]
fn failed_statement_and_nested_savepoint_preserve_prior_writes() {
    let (_, db) = database();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE t(id INTEGER PRIMARY KEY, n INTEGER UNIQUE); BEGIN; INSERT INTO t VALUES(1,10); SAVEPOINT s; INSERT INTO t VALUES(2,20)").unwrap();
    assert!(conn.execute("INSERT INTO t VALUES(3,30),(4,10)").is_err());
    assert_eq!(
        integers(&conn, "SELECT id FROM t ORDER BY id"),
        [vec![1], vec![2]]
    );
    conn.execute("ROLLBACK TO s; RELEASE s; COMMIT").unwrap();
    assert_eq!(integers(&conn, "SELECT id,n FROM t"), [vec![1, 10]]);
    conn.execute("BEGIN; UPDATE t SET n=99; CREATE TABLE discarded(x); ROLLBACK")
        .unwrap();
    assert_eq!(integers(&conn, "SELECT n FROM t"), [vec![10]]);
    assert_eq!(
        integers(
            &conn,
            "SELECT count(*) FROM sqlite_schema WHERE name='discarded'"
        ),
        [vec![0]]
    );
}

#[test]
fn two_connections_keep_old_reads_and_refuse_a_stale_upgrade() {
    let (_, db) = database();
    let reader = db.connect().unwrap();
    reader
        .execute("CREATE TABLE t(n INTEGER); INSERT INTO t VALUES(1); BEGIN")
        .unwrap();
    assert_eq!(integers(&reader, "SELECT n FROM t"), [vec![1]]);
    let writer = db.connect().unwrap();
    writer.execute("UPDATE t SET n=2").unwrap();
    assert_eq!(integers(&reader, "SELECT n FROM t"), [vec![1]]);
    assert!(reader.execute("UPDATE t SET n=3").is_err());
    reader.execute("ROLLBACK").unwrap();
    assert_eq!(integers(&reader, "SELECT n FROM t"), [vec![2]]);
}

#[path = "support/buffered_commit.rs"]
mod buffered_commit;

#[test]
fn buffered_writers_resolve_last_close_by_original_id() {
    check_buffered_resolution(mako_sql::JournalPolicy::Wal);
}

#[test]
fn buffered_writers_resolve_last_close_with_reader_exclusion() {
    check_buffered_resolution(mako_sql::JournalPolicy::Rollback);
}

fn check_buffered_resolution(policy: mako_sql::JournalPolicy) {
    use mako_kv::{ErrorKind, Outcome};
    for older_first in [false, true] {
        for commit in [false, true] {
            let backend = Arc::new(MemoryBackend::new([1]));
            let db = Database::new(backend.clone(), 1, [7; 16]);
            db.initialize_with_policy(policy).unwrap();
            let conn = db.connect().unwrap();
            conn.execute(
                "PRAGMA foreign_keys=ON;
                CREATE TABLE t(id INTEGER PRIMARY KEY,k TEXT NOT NULL,v INTEGER);
                CREATE UNIQUE INDEX t_k ON t(k);
                CREATE TABLE child(id REFERENCES t DEFERRABLE INITIALLY DEFERRED);
                INSERT INTO t VALUES(1,'k001',10),(2,'k002',20)",
            )
            .unwrap();
            let mut last = buffered_commit::stage(&conn, older_first);
            let claims = backend.active_writers();
            assert_eq!(claims.len(), 1);
            let id = claims[0].0;
            let before = [vec![1, 10], vec![2, 20]];
            let after = [vec![1, 11], vec![2, 22]];
            assert_eq!(integers(&conn, buffered_commit::CHECK), after);
            assert_eq!(
                integers(&db.connect().unwrap(), buffered_commit::CHECK),
                before
            );
            let expected = if commit {
                backend.lose_next_commit_reply();
                Outcome::Commit
            } else {
                // A deferred violation forces rollback when the last writer halts.
                conn.execute("INSERT INTO child VALUES(999)").unwrap();
                backend.lose_next_rollback_reply();
                Outcome::Abort
            };
            last.step().unwrap_err();
            let err = conn.last_storage_error().unwrap();
            assert_eq!(err.kind(), ErrorKind::UnknownCommit);
            assert_eq!(err.transaction_id(), Some(id));
            drop(last);
            assert!(backend.active_writers().is_empty());
            for _ in 0..2 {
                assert_eq!(db.resolve(id).unwrap(), expected);
            }
            conn.execute("SELECT 1").unwrap_err();
            assert_eq!(
                conn.last_storage_error().unwrap().transaction_id(),
                Some(id)
            );
            let fresh = db.connect().unwrap();
            assert_eq!(integers(&fresh, "SELECT count(*) FROM child"), [vec![0]]);
            let rows = if commit { after } else { before };
            assert_eq!(integers(&fresh, buffered_commit::CHECK), rows);
            assert_eq!(
                integers(&fresh, "SELECT id,v FROM t NOT INDEXED ORDER BY id"),
                rows
            );
            assert!(backend.unavailable_contracts().is_empty());
        }
    }
}

#[test]
fn uncertain_commit_is_resolved_without_replaying_sql() {
    use mako_kv::{Backend, ErrorKind, Outcome};
    let (backend, db) = database();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE t(n INTEGER); BEGIN; INSERT INTO t VALUES(42)")
        .unwrap();
    backend.lose_next_commit_reply();
    assert!(conn.execute("COMMIT").is_err());
    let error = conn.last_storage_error().unwrap();
    assert_eq!(error.kind(), ErrorKind::UnknownCommit);
    assert_eq!(
        backend.resolve(error.transaction_id().unwrap()).unwrap(),
        Outcome::Commit
    );
    let fresh = db.connect().unwrap();
    assert_eq!(integers(&fresh, "SELECT n FROM t"), [vec![42]]);
}

#[test]
fn attached_catalogs_share_atomic_commit_and_rollback() {
    let backend = Arc::new(MemoryBackend::new([1]));
    let main = Database::new(backend.clone(), 1, [7; 16]);
    let other = Database::new(backend, 1, [8; 16]);
    main.initialize().unwrap();
    other.initialize().unwrap();
    let main = main.with_catalog("other", &other).unwrap();
    let conn = main.connect().unwrap();
    conn.execute("CREATE TABLE t(n INTEGER); ATTACH 'other' AS aux; CREATE TABLE aux.t(n INTEGER)")
        .unwrap();
    conn.execute("BEGIN; INSERT INTO main.t VALUES(1); INSERT INTO aux.t VALUES(2); ROLLBACK")
        .unwrap();
    assert_eq!(
        integers(
            &conn,
            "SELECT (SELECT count(*) FROM main.t),(SELECT count(*) FROM aux.t)"
        ),
        [vec![0, 0]]
    );
    conn.execute("BEGIN; INSERT INTO main.t VALUES(3); INSERT INTO aux.t VALUES(4); COMMIT")
        .unwrap();
    assert_eq!(
        integers(
            &conn,
            "SELECT (SELECT sum(n) FROM main.t),(SELECT sum(n) FROM aux.t)"
        ),
        [vec![3, 4]]
    );
    let reopened = other.connect().unwrap();
    assert_eq!(integers(&reopened, "SELECT n FROM t"), [vec![4]]);
}

fn record_database() -> Database {
    database().1
}

#[test]
fn locale_names_require_application_registration() {
    let (_, db) = database();
    let conn = db.connect().unwrap();
    for name in ["en", "fr-FR", "en-US-u-kf-upper"] {
        let sql = format!("SELECT 'a'='A' COLLATE \"{name}\"");
        assert!(conn.execute(&sql).is_err(), "unregistered {name}");
    }
    assert_eq!(integers(&conn, "SELECT 'a'='A' COLLATE NOCASE"), [vec![1]]);
}

#[path = "support/large_records.rs"]
mod large_records;

#[test]
fn serialization_initializes_an_empty_native_image() {
    let database = turso_core::Database::open_file(
        Arc::new(turso_core::MemoryIO::new()),
        ":memory:",
        Arc::new(turso_sqlite::SqliteDialect),
    )
    .unwrap();
    let connection = database
        .connect(turso_core::ConnectOpts::new(
            turso_core::SessionRole::Superuser,
        ))
        .unwrap();
    let bytes = connection.serialize("main").unwrap();
    assert!(
        bytes.len() >= 512,
        "an empty SQLite database still has its header page"
    );
    assert_eq!(&bytes[..16], b"SQLite format 3\0");
    assert!(connection.get_auto_commit());
    connection
        .execute("CREATE TABLE t(x); INSERT INTO t VALUES(42)")
        .unwrap();
}

#[test]
fn precommit_io_failure_releases_writer_and_preserves_cleanup_outcome() {
    use mako_kv::{ErrorKind, Outcome};
    for lost_cleanup in [false, true] {
        let backend = Arc::new(MemoryBackend::new([1]));
        let db = Database::new(backend.clone(), 1, [77; 16]);
        db.initialize_with_policy(mako_sql::JournalPolicy::Rollback)
            .unwrap();
        let conn = db.connect().unwrap();
        let idle = conn.get_tx_state();
        conn.execute("BEGIN; CREATE TABLE discarded(x); INSERT INTO discarded VALUES(6)")
            .unwrap();
        let claims = backend.active_writers();
        assert_eq!(claims.len(), 1);
        let id = claims[0].0;
        backend.fail_next_reader_exclusion();
        if lost_cleanup {
            backend.lose_next_rollback_reply();
        }
        let sql = conn.execute("COMMIT").unwrap_err();
        assert_eq!(sql.sqlite_result_code(), 10);
        assert!(
            sql.to_string()
                .contains("injected reader exclusion failure"),
            "{sql}"
        );
        let error = conn.last_storage_error().unwrap();
        assert_eq!(error.transaction_id(), Some(id));
        assert!(backend.active_writers().is_empty());
        assert_eq!(db.resolve(id).unwrap(), Outcome::Abort);
        if lost_cleanup {
            assert_eq!(error.kind(), ErrorKind::UnknownCommit);
            assert!(sql.to_string().contains("lost rollback reply"), "{sql}");
            conn.execute("SELECT 1").unwrap_err();
            assert_eq!(
                conn.last_storage_error().unwrap().transaction_id(),
                Some(id)
            );
        } else {
            assert_eq!(error.kind(), ErrorKind::IOError);
            assert!(conn.get_auto_commit());
            assert_eq!(conn.get_tx_state(), idle);
            conn.execute("BEGIN; CREATE TABLE discarded(x); ROLLBACK")
                .unwrap();
        }
        let fresh = db.connect().unwrap();
        assert_eq!(
            integers(
                &fresh,
                "SELECT count(*) FROM sqlite_schema WHERE name='discarded'"
            ),
            [vec![0]]
        );
        assert!(backend.unavailable_contracts().is_empty());
    }
}

#[path = "support/interrupt_index.rs"]
mod interrupt_index;

#[test]
fn interrupt_index_reader_and_returning_writer() {
    let (backend, db) = database();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE t(id INTEGER PRIMARY KEY,k TEXT NOT NULL,v INTEGER); CREATE UNIQUE INDEX t_k ON t(k); INSERT INTO t VALUES(1,'k001',10),(2,'k002',20),(3,'k003',30)").unwrap();
    interrupt_index::interrupt_index_operations(&conn);
    assert_eq!(
        integers(&db.connect().unwrap(), interrupt_index::CHECK),
        [vec![1, 11], vec![2, 20], vec![3, 30], vec![129, 1290]]
    );
    assert!(backend.active_writers().is_empty());
    assert!(backend.unavailable_contracts().is_empty());
}

#[test]
fn seek_path_reduces_provider_reads_only_with_validation() {
    let (backend, db) = database();
    let conn = db.connect().unwrap();
    conn.execute(
        "CREATE TABLE t(x INTEGER UNIQUE);
        WITH RECURSIVE seq(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM seq WHERE n<256)
        INSERT INTO t SELECT n FROM seq",
    )
    .unwrap();
    for sql in [
        "SELECT x FROM t NOT INDEXED ORDER BY rowid",
        "SELECT x FROM t WHERE x<=256 ORDER BY x DESC",
    ] {
        let run = |validated| {
            backend.set_alias_validation(Ok(validated));
            let before = backend.alias_gets();
            let rows = integers(&conn, sql);
            (rows, backend.alias_gets() - before)
        };
        let (reference, ordinary) = run(false);
        let (actual, cached) = run(true);
        assert_eq!(actual, reference);
        assert_eq!(actual.len(), 256);
        eprintln!("{sql}: {cached} validated, {ordinary} ordinary KV gets");
        assert!(cached * 2 < ordinary);
    }
}

#[test]
fn seek_path_propagates_authority_failure_without_reading_more_rows() {
    let (backend, db) = database();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE t(x); INSERT INTO t VALUES(1),(2),(3),(4)")
        .unwrap();
    // A constant projection avoids any record or rowid refresh on this path.
    let mut stmt = conn.prepare("SELECT 1 FROM t").unwrap();
    for _ in 0..2 {
        assert!(matches!(stmt.step().unwrap(), mako_sql::StepResult::Row));
    }
    let before = backend.alias_gets();
    backend.set_alias_validation(Err(mako_kv::Error::new(
        mako_kv::ErrorKind::IOError,
        "injected lost authority",
    )));
    let error = stmt
        .step()
        .expect_err("must validate the path before reuse");
    assert!(
        error.to_string().contains("injected lost authority"),
        "{error}"
    );
    assert_eq!(backend.alias_gets(), before);
}

#[path = "support/reader_exclusion.rs"]
mod reader_exclusion;

#[test]
fn rollback_catalog_reader_exclusion() {
    let backend = Arc::new(MemoryBackend::new([1]));
    reader_exclusion::rollback_readers(Database::new(backend.clone(), 1, [7; 16]));
    assert!(backend.active_writers().is_empty());
    assert!(backend.unavailable_contracts().is_empty());
}

#[test]
fn journal_transition_idle_membership_and_retry() {
    use mako_sql::JournalPolicy;
    for (policy, target) in [
        (JournalPolicy::Wal, "delete"),
        (JournalPolicy::Rollback, "wal"),
    ] {
        for access in [
            "open",
            "pragma",
            "literal",
            "table",
            "prepare",
            "transaction",
        ] {
            let backend = Arc::new(MemoryBackend::new([1]));
            let db = Database::new(backend.clone(), 1, [7; 16]);
            db.initialize_with_policy(policy).unwrap();
            let a = db.connect().unwrap();
            a.execute("CREATE TABLE t(v); INSERT INTO t VALUES(1),(10)")
                .unwrap();
            let b = db.connect().unwrap();
            let prepared = (access == "prepare").then(|| b.prepare("SELECT * FROM t").unwrap());
            match access {
                "pragma" => b.execute("PRAGMA journal_mode").unwrap(),
                "literal" => b.execute("SELECT 1").unwrap(),
                "table" => b.execute("SELECT * FROM t").unwrap(),
                "transaction" => b.execute("BEGIN; SELECT * FROM t").unwrap(),
                _ => (),
            }
            let change = format!("PRAGMA journal_mode={target}");
            if (policy == JournalPolicy::Wal && access != "open") || access == "transaction" {
                assert_eq!(
                    a.execute(&change).unwrap_err().sqlite_result_code(),
                    5,
                    "{policy:?} {access}"
                );
            } else {
                a.execute(&change).unwrap();
            }
            assert!(a.get_auto_commit());
            assert!(backend.active_writers().is_empty());
            assert_eq!(
                integers(&db.connect().unwrap(), "SELECT sum(v) FROM t"),
                [vec![11]]
            );
            drop(prepared);
            if !b.get_auto_commit() {
                b.execute("ROLLBACK").unwrap();
            }
            drop(b);
            a.execute(&change).unwrap();
            let fresh = db.connect().unwrap();
            let mut check = fresh.prepare("PRAGMA journal_mode").unwrap();
            assert!(matches!(check.step().unwrap(), mako_sql::StepResult::Row));
            assert_eq!(check.row().unwrap().get::<String>(0).unwrap(), target);
            assert!(backend.unavailable_contracts().is_empty());
        }
    }
}

#[test]
fn journal_wait_cancellation() {
    let backend = Arc::new(MemoryBackend::new([1]));
    reader_exclusion::journal_wait_cancellation(Database::new(backend.clone(), 1, [7; 16]));
    assert!(backend.active_writers().is_empty());
    assert!(backend.unavailable_contracts().is_empty());
}

#[test]
fn journal_wait_retains_reservation_and_resolves_original_cleanup() {
    use mako_kv::{ErrorKind, Outcome};
    use mako_sql::{JournalPolicy, StepResult};
    let backend = Arc::new(MemoryBackend::new([1]));
    let db = Database::new(backend.clone(), 1, [7; 16]);
    db.initialize_with_policy(JournalPolicy::Rollback).unwrap();
    let a = db.connect().unwrap();
    a.execute("CREATE TABLE t(v); INSERT INTO t VALUES(11)")
        .unwrap();
    let b = db.connect().unwrap();
    b.execute("BEGIN; SELECT * FROM t").unwrap();
    a.set_busy_handler(Some(Box::new(|_| 1)));
    let mut change = a.prepare("PRAGMA journal_mode=WAL").unwrap();
    let StepResult::Sleep { duration } = change.step().unwrap() else {
        panic!("expected pending journal change");
    };
    std::thread::sleep(duration);
    let claims = backend.active_writers();
    assert_eq!(claims.len(), 1);
    let id = claims[0].0;
    assert!(matches!(change.step().unwrap(), StepResult::Sleep { .. }));
    assert_eq!(backend.active_writers(), claims);
    backend.lose_next_rollback_reply();
    change.reset().unwrap_err();
    let error = a.last_storage_error().unwrap();
    assert_eq!(error.transaction_id(), Some(id));
    assert_eq!(error.kind(), ErrorKind::UnknownCommit);
    assert!(backend.active_writers().is_empty());
    assert_eq!(db.resolve(id).unwrap(), Outcome::Abort);
    a.execute("SELECT 1").unwrap_err();
    b.execute("ROLLBACK").unwrap();
    assert_eq!(
        integers(&db.connect().unwrap(), "SELECT v FROM t"),
        [vec![11]]
    );
    assert!(backend.unavailable_contracts().is_empty());
}

#[test]
fn journal_initial_capture_requires_confirmed_cleanup_before_retry() {
    use mako_kv::{ErrorKind, Outcome};
    use mako_sql::{JournalPolicy, StepResult};
    for lose_reply in [false, true] {
        let backend = Arc::new(MemoryBackend::new([1]));
        let db = Database::new(backend.clone(), 1, [7; 16]);
        db.initialize_with_policy(JournalPolicy::Rollback).unwrap();
        let a = db.connect().unwrap();
        a.execute("CREATE TABLE t(v); INSERT INTO t VALUES(11)")
            .unwrap();
        let b = db.connect().unwrap();
        let mut stmt = a.prepare("PRAGMA journal_mode=WAL").unwrap();
        b.execute("BEGIN EXCLUSIVE").unwrap();
        let peer = backend.active_writers();
        assert_eq!(peer.len(), 1);
        a.set_busy_handler(Some(Box::new(move |n| {
            assert!(!lose_reply, "an uncertain rollback cannot be retried");
            assert_eq!(n, 0);
            1
        })));
        if lose_reply {
            backend.lose_next_rollback_reply();
            stmt.step().unwrap_err();
            let error = a.last_storage_error().unwrap();
            assert_eq!(error.kind(), ErrorKind::UnknownCommit);
            assert_eq!(
                db.resolve(error.transaction_id().unwrap()).unwrap(),
                Outcome::Abort
            );
            assert_eq!(backend.active_writers(), peer);
            b.execute("ROLLBACK").unwrap();
            a.execute("PRAGMA journal_mode").unwrap_err();
        } else {
            let StepResult::Sleep { duration } = stmt.step().unwrap() else {
                panic!("expected blocked initial capture");
            };
            let error = a.last_storage_error().unwrap();
            assert_eq!(error.kind(), ErrorKind::Busy);
            let aborted = error.transaction_id().unwrap();
            assert_eq!(db.resolve(aborted).unwrap(), Outcome::Abort);
            assert_eq!(backend.active_writers(), peer);
            b.execute("ROLLBACK").unwrap();
            std::thread::sleep(duration);
            assert!(matches!(stmt.step().unwrap(), StepResult::Row));
            let active = backend.active_writers();
            assert_eq!(active.len(), 1);
            assert_ne!(active[0].0, aborted);
            assert!(matches!(stmt.step().unwrap(), StepResult::Done));
            assert_eq!(db.resolve(active[0].0).unwrap(), Outcome::Commit);
        }
        drop(stmt);
        assert!(backend.active_writers().is_empty());
        let fresh = db.connect().unwrap();
        let mut mode = fresh.prepare("PRAGMA journal_mode").unwrap();
        assert!(matches!(mode.step().unwrap(), StepResult::Row));
        assert_eq!(
            mode.row().unwrap().get::<String>(0).unwrap(),
            if lose_reply { "delete" } else { "wal" }
        );
        drop(mode);
        assert_eq!(integers(&fresh, "SELECT v FROM t"), [vec![11]]);
        assert!(backend.unavailable_contracts().is_empty());
    }
}

#[test]
fn attached_journal_headers_share_one_decision() {
    use mako_kv::{ErrorKind, Outcome};
    use mako_sql::{JournalPolicy, StepResult};
    for action in [
        "commit",
        "interrupt",
        "decline",
        "lost",
        "reset",
        "drop",
        "capture-release",
        "capture-reset",
        "capture-lost",
        "capture-drop",
        "capture-interrupt",
    ] {
        let backend = Arc::new(MemoryBackend::new([1, 2]));
        let main = Database::new(backend.clone(), 1, [7; 16]);
        let aux = Database::new(backend.clone(), 2, [8; 16]);
        for db in [&main, &aux] {
            db.initialize_with_policy(JournalPolicy::Rollback).unwrap();
            db.connect()
                .unwrap()
                .execute("CREATE TABLE t(v); INSERT INTO t VALUES(11)")
                .unwrap();
        }
        let main = main.with_catalog("aux", &aux).unwrap();
        let a = main.connect().unwrap();
        a.execute("ATTACH 'aux' AS aux").unwrap();
        let b = main.connect().unwrap();
        let mut stmt = a.prepare("PRAGMA journal_mode=WAL").unwrap();
        let capture = action.starts_with("capture-");
        let waiting = capture || matches!(action, "decline" | "reset" | "drop");
        if waiting {
            b.execute(if capture {
                "BEGIN EXCLUSIVE"
            } else {
                "BEGIN; SELECT * FROM t"
            })
            .unwrap();
            a.set_busy_handler(Some(Box::new(|n| i32::from(n == 0))));
        }
        let first = stmt.step().unwrap();
        let delay = match first {
            StepResult::Row if !waiting => None,
            StepResult::Sleep { duration } if waiting => Some(duration),
            other => panic!("{action}: unexpected {other:?}"),
        };
        let claims = backend.active_writers();
        assert_eq!(claims.len(), 2);
        assert_eq!(claims[0].0 != claims[1].0, capture);
        assert_ne!(claims[0].1, claims[1].1);
        let id = claims
            .iter()
            .find(|(_, scope)| scope.table() == 2)
            .unwrap()
            .0;
        match action {
            "capture-release" => {
                b.execute("ROLLBACK").unwrap();
                std::thread::sleep(delay.unwrap());
                assert!(matches!(stmt.step().unwrap(), StepResult::Row));
                let resumed = backend.active_writers();
                assert_eq!(resumed.len(), 2);
                assert!(resumed.iter().all(|(owner, _)| *owner == id));
                assert!(matches!(stmt.step().unwrap(), StepResult::Done));
            }
            "capture-lost" => {
                backend.lose_next_rollback_reply();
                stmt.reset().unwrap_err();
                let error = a.last_storage_error().unwrap();
                assert_eq!(error.kind(), ErrorKind::UnknownCommit);
                assert_eq!(error.transaction_id(), Some(id));
                a.execute("SELECT 1").unwrap_err();
            }
            "lost" => {
                backend.lose_next_commit_reply();
                stmt.step().unwrap_err();
                let error = a.last_storage_error().unwrap();
                assert_eq!(error.kind(), ErrorKind::UnknownCommit);
                assert_eq!(error.transaction_id(), Some(id));
                a.execute("SELECT 1").unwrap_err();
            }
            "commit" => assert!(matches!(stmt.step().unwrap(), StepResult::Done)),
            "interrupt" | "capture-interrupt" => {
                a.interrupt();
                if let Some(duration) = delay {
                    std::thread::sleep(duration);
                }
                assert!(matches!(stmt.step().unwrap(), StepResult::Interrupt));
            }
            "decline" => {
                std::thread::sleep(delay.unwrap());
                assert!(matches!(stmt.step().unwrap(), StepResult::Busy));
            }
            "reset" | "capture-reset" => stmt.reset().unwrap(),
            "drop" | "capture-drop" => (),
            _ => unreachable!(),
        }
        drop(stmt);
        if waiting && action != "capture-release" {
            b.execute("ROLLBACK").unwrap();
        }
        let publish = matches!(action, "commit" | "lost" | "capture-release");
        assert!(backend.active_writers().is_empty());
        for db in [&main, &aux] {
            assert_eq!(
                db.resolve(id).unwrap(),
                if publish {
                    Outcome::Commit
                } else {
                    Outcome::Abort
                }
            );
            let fresh = db.connect().unwrap();
            let mut mode = fresh.prepare("PRAGMA journal_mode").unwrap();
            assert!(matches!(mode.step().unwrap(), StepResult::Row));
            assert_eq!(
                mode.row().unwrap().get::<String>(0).unwrap(),
                if publish { "wal" } else { "delete" },
                "{action}"
            );
            drop(mode);
            assert_eq!(integers(&fresh, "SELECT v FROM t"), [vec![11]]);
        }
        assert!(backend.unavailable_contracts().is_empty());
    }
}

#[test]
fn nested_marks_before_first_write_rebind_both_catalogs() {
    let backend = Arc::new(MemoryBackend::new([1]));
    let main = Database::new(backend.clone(), 1, [0xff; 16]);
    let other = Database::new(backend.clone(), 1, [0xfe; 16]);
    main.initialize().unwrap();
    other.initialize().unwrap();
    let main = main.with_catalog("other", &other).unwrap();
    let conn = main.connect().unwrap();
    conn.execute(
        "CREATE TABLE t(id INTEGER PRIMARY KEY, n INTEGER UNIQUE);
         ATTACH 'other' AS aux;
         CREATE TABLE aux.t(id INTEGER PRIMARY KEY, n INTEGER UNIQUE);
         BEGIN; SAVEPOINT outer_mark; SAVEPOINT inner_mark;
         INSERT INTO t VALUES(1,11);
         INSERT INTO aux.t VALUES(2,22);
         ROLLBACK TO inner_mark; RELEASE inner_mark;
         INSERT INTO t VALUES(3,33); INSERT INTO aux.t VALUES(4,44);",
    )
    .unwrap();
    assert_eq!(
        integers(&conn, "SELECT n FROM t UNION ALL SELECT n FROM aux.t"),
        [vec![33], vec![44]]
    );
    assert!(conn
        .execute("INSERT INTO aux.t VALUES(5,55),(6,44)")
        .is_err());
    assert_eq!(integers(&conn, "SELECT id FROM aux.t"), [vec![4]]);
    conn.execute(
        "ROLLBACK TO outer_mark; RELEASE outer_mark;
         INSERT INTO t VALUES(7,11); INSERT INTO aux.t VALUES(8,22); COMMIT",
    )
    .unwrap();
    drop(conn);
    let conn = main.connect().unwrap();
    assert_eq!(integers(&conn, "SELECT id FROM t WHERE n=11"), [vec![7]]);
    assert_eq!(
        integers(&other.connect().unwrap(), "SELECT id FROM t WHERE n=22"),
        [vec![8]]
    );
    assert!(backend.unavailable_contracts().is_empty());
}
