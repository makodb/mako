//! Crash recovery of an attached SQL catalog on a separate owner.
use super::{query, resolve_original, support, Cluster};
use mako_kv::{ErrorKind, Outcome};
use mako_sql::{Database, JournalPolicy, StepResult};
use serde_json::json;

#[test]
fn sql_attached_owner_loss_before_prepare_aborts_both_catalogs() {
    recover(Outcome::Abort, Change::Tables);
}

#[test]
fn sql_prepared_attached_owner_recovers_both_catalogs_after_commit() {
    recover(Outcome::Commit, Change::Tables);
}

#[test]
fn sql_attached_journal_owner_loss_before_prepare_rolls_back_both_headers() {
    recover(Outcome::Abort, Change::Journal);
}

#[test]
fn sql_attached_journal_owner_loss_after_commit_recovers_both_headers() {
    recover(Outcome::Commit, Change::Journal);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Change {
    Tables,
    Journal,
}

fn recover(expected: Outcome, change: Change) {
    use mako_runtime::client::completion_pause;

    let mut cluster = Cluster::new();
    let (backend, captures) = cluster.observed_backend();
    let aux = Database::new(backend.clone(), 1, support::AUX_NAMESPACE);
    let db = Database::new(backend, 1, support::NAMESPACE)
        .with_catalog("aux", &aux)
        .unwrap();
    for catalog in [&db, &aux] {
        catalog
            .initialize_with_policy(JournalPolicy::Rollback)
            .unwrap();
    }
    let seed = db.connect().unwrap();
    seed.execute(
        "ATTACH 'aux' AS aux; BEGIN;
        CREATE TABLE main.t(id INTEGER PRIMARY KEY, k TEXT, v INTEGER);
        CREATE UNIQUE INDEX main.by_k ON t(k);
        CREATE TABLE aux.t(id INTEGER PRIMARY KEY, k TEXT, v INTEGER);
        CREATE UNIQUE INDEX aux.by_k ON t(k);
        INSERT INTO main.t VALUES(1,'old-main',10);
        INSERT INTO aux.t VALUES(1,'old-aux',20); COMMIT",
    )
    .unwrap();
    drop(seed);

    let prefix = |namespace| mako_sql_storage::Database::new(namespace).scope_prefix();
    let lo = prefix(support::AUX_NAMESPACE);
    let mut hi = lo.clone();
    *hi.last_mut().unwrap() += 1;
    cluster.move_range(lo.clone(), hi, 0, 1);
    assert_eq!(support::owner(&prefix(support::NAMESPACE)), 0);
    assert_eq!(support::owner(&lo), 1);

    let writer = db.connect().unwrap();
    writer.execute("ATTACH 'aux' AS aux").unwrap();
    let mut journal = match change {
        Change::Tables => {
            writer
                .execute(
                    "BEGIN EXCLUSIVE;
        UPDATE main.t SET k='new-main',v=v+1 WHERE id=1;
        UPDATE aux.t SET k='new-aux',v=v+1 WHERE id=1;
        CREATE TABLE main.marker(v); INSERT INTO main.marker VALUES(1);
        CREATE TABLE aux.marker(v); INSERT INTO aux.marker VALUES(2)",
                )
                .unwrap();
            None
        }
        Change::Journal => {
            let mut stmt = writer.prepare("PRAGMA journal_mode=WAL").unwrap();
            assert!(matches!(stmt.step().unwrap(), StepResult::Row));
            assert_eq!(stmt.row().unwrap().get::<String>(0).unwrap(), "wal");
            Some(stmt)
        }
    };
    let history = captures();
    let id = *history.last().unwrap();
    assert_eq!(id.coordinator, 0);
    let pause = match expected {
        Outcome::Abort => completion_pause::before_prepare(id),
        Outcome::Commit => completion_pause::arm(id, 0),
    }
    .unwrap();
    // Drive completion on the original thread so the suspended journal
    // statement retains its execution context through the injected crash.
    std::thread::scope(|scope| {
        let peer = &mut cluster.peer;
        let backend = &cluster.backend;
        scope.spawn(move || {
            pause.wait(std::time::Duration::from_secs(10)).unwrap();
            let saved = backend.test_transaction_entry(id).unwrap().unwrap();
            assert_eq!(
                saved
                    .transaction
                    .members
                    .iter()
                    .map(|m| m.owner)
                    .collect::<Vec<_>>(),
                [0, 1]
            );
            if expected == Outcome::Commit {
                assert_eq!(saved.decision, Some(Outcome::Commit));
                assert_eq!(saved.participant.unwrap().outcome, Some(Outcome::Commit));
                let remote = peer.ok(json!({"command":"participant","id":id}));
                assert_eq!(remote["id"], json!(id));
                assert_eq!(remote["prepared"], true);
                assert!(remote["outcome"].is_null());
            } else {
                assert!(saved.begun && saved.decision.is_none() && saved.participant.is_none());
            }
            peer.crash();
            pause.resume();
        });
        if let Some(stmt) = journal.as_mut() {
            stmt.step().unwrap_err();
        } else {
            writer.execute("COMMIT").unwrap_err();
        }
    });
    drop(journal);
    let error = writer.last_storage_error().unwrap();
    assert_eq!(error.kind(), ErrorKind::UnknownCommit, "{error}");
    assert_eq!(error.transaction_id(), Some(id));
    cluster.restart_peer();
    resolve_original(&db, id, expected);
    let remote = cluster.peer.ok(json!({"command":"participant","id":id}));
    assert_eq!(remote["id"], json!(id));
    assert_eq!(remote["outcome"], format!("{expected:?}"));
    writer.execute("SELECT 1").unwrap_err();
    assert_eq!(
        writer.last_storage_error().unwrap().transaction_id(),
        Some(id)
    );
    assert_eq!(captures(), history);
    drop(writer);

    let fresh = db.connect().unwrap();
    fresh.execute("ATTACH 'aux' AS aux").unwrap();
    cluster
        .peer
        .ok(json!({"command":"connect","with_aux":true}));
    cluster
        .peer
        .ok(json!({"command":"execute","sql":"ATTACH 'aux' AS aux"}));
    let mut verify = |sql: &str, rows: serde_json::Value| {
        assert_eq!(json!(query(&fresh, sql)), rows, "{sql}");
        assert_eq!(
            cluster.peer.ok(json!({"command":"query","sql":sql}))["rows"],
            rows,
            "{sql}"
        );
    };
    let tables_changed = change == Change::Tables && expected == Outcome::Commit;
    let mode = if change == Change::Journal && expected == Outcome::Commit {
        "wal"
    } else {
        "delete"
    };
    for (schema, value, marker) in [("main", 10, 1), ("aux", 20, 2)] {
        verify(&format!("PRAGMA {schema}.journal_mode"), json!([[mode]]));
        let key = format!("{}-{schema}", if tables_changed { "new" } else { "old" });
        let row = json!([[1, key, value + i32::from(tables_changed)]]);
        for index in ["INDEXED BY by_k", "NOT INDEXED"] {
            verify(
                &format!("SELECT id,k,v FROM {schema}.t {index} ORDER BY k"),
                row.clone(),
            );
        }
        verify(&format!("PRAGMA {schema}.integrity_check"), json!([["ok"]]));
        verify(
            &format!("SELECT count(*) FROM {schema}.sqlite_schema WHERE name='marker'"),
            json!([[i32::from(tables_changed)]]),
        );
        if tables_changed {
            verify(&format!("SELECT v FROM {schema}.marker"), json!([[marker]]));
        }
    }
    fresh
        .execute("BEGIN EXCLUSIVE; UPDATE main.t SET v=v+2; UPDATE aux.t SET v=v+2; COMMIT")
        .unwrap();
    resolve_original(&db, id, expected);
    let delta = i32::from(tables_changed) + 2;
    verify(
        "SELECT main.t.v,aux.t.v FROM main.t JOIN aux.t USING(id)",
        json!([[10 + delta, 20 + delta]]),
    );
}
