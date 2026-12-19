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

#[test]
fn sql_attached_legacy_rename_owner_loss_before_prepare_restores_both_names() {
    recover(Outcome::Abort, Change::LegacyRename);
}

#[test]
fn sql_attached_legacy_rename_owner_loss_after_commit_recovers_both_views() {
    recover(Outcome::Commit, Change::LegacyRename);
}

#[test]
fn sql_attached_quoted_column_loss_before_prepare_restores_original_literals() {
    recover(Outcome::Abort, Change::QuotedColumn);
}

#[test]
fn sql_attached_quoted_column_loss_after_commit_recovers_rewritten_literals() {
    recover(Outcome::Commit, Change::QuotedColumn);
}

#[test]
fn sql_attached_drop_column_before_prepare_restores_values_and_indexes() {
    recover(Outcome::Abort, Change::DropColumn);
}

#[test]
fn sql_attached_drop_column_after_commit_recovers_smaller_rows_and_indexes() {
    recover(Outcome::Commit, Change::DropColumn);
}

#[test]
fn sql_attached_view_trigger_before_prepare_restores_original_bodies() {
    recover(Outcome::Abort, Change::ViewTrigger);
}

#[test]
fn sql_attached_view_trigger_after_commit_recovers_rewrites_and_audit_rows() {
    recover(Outcome::Commit, Change::ViewTrigger);
}

#[test]
fn sql_attached_writable_schema_before_prepare_restores_catalogs_and_rows() {
    recover(Outcome::Abort, Change::WritableSchema);
}

#[test]
fn sql_attached_writable_schema_after_commit_recovers_defaults_and_rows() {
    recover(Outcome::Commit, Change::WritableSchema);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Change {
    Tables,
    WritableSchema,
    Journal,
    LegacyRename,
    QuotedColumn,
    DropColumn,
    ViewTrigger,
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
    if change == Change::LegacyRename {
        seed.execute(
            "BEGIN;
             CREATE VIEW main.lookup AS SELECT k FROM t;
             CREATE VIEW aux.lookup AS SELECT k FROM t;
             COMMIT",
        )
        .unwrap();
    }
    if change == Change::QuotedColumn {
        seed.execute(
            r#"BEGIN;
               CREATE TABLE main.q(x TEXT CHECK(x<>"bad"),y TEXT AS (x||"suffix") STORED);
               CREATE INDEX main.by_suffix ON q(x||"suffix");
               CREATE TABLE aux.q(x TEXT CHECK(x<>"bad"),y TEXT AS (x||"suffix") STORED);
               CREATE INDEX aux.by_suffix ON q(x||"suffix");
               INSERT INTO main.q VALUES('old-main');
               INSERT INTO aux.q VALUES('old-aux');
               COMMIT"#,
        )
        .unwrap();
    }
    if change == Change::DropColumn {
        seed.execute(
            r#"BEGIN;
               CREATE TABLE main.q(x TEXT CHECK(x<>"bad"),extra,y TEXT AS (x||"suffix") STORED);
               CREATE INDEX main.by_suffix ON q(x||"suffix");
               CREATE TABLE aux.q(x TEXT CHECK(x<>"bad"),extra,y TEXT AS (x||"suffix") STORED);
               CREATE INDEX aux.by_suffix ON q(x||"suffix");
               INSERT INTO main.q VALUES('old-main',10);
               INSERT INTO aux.q VALUES('old-aux',20);
               COMMIT"#,
        )
        .unwrap();
    }
    if change == Change::ViewTrigger {
        seed.execute(
            r#"BEGIN;
               CREATE TABLE main.q(x,extra);
               CREATE TABLE aux.q(x,extra);
               CREATE TABLE main.audit(val);
               CREATE TABLE aux.audit(val);
               CREATE VIEW main.v AS SELECT x||"tag" AS val FROM q;
               CREATE VIEW aux.v AS SELECT x||"tag" AS val FROM q;
               CREATE TRIGGER main.tr AFTER INSERT ON q BEGIN INSERT INTO audit VALUES(new.x||"tag"); END;
               CREATE TRIGGER aux.tr AFTER INSERT ON q BEGIN INSERT INTO audit VALUES(new.x||"tag"); END;
               INSERT INTO main.q VALUES('old-main',10);
               INSERT INTO aux.q VALUES('old-aux',20);
               COMMIT"#,
        )
        .unwrap();
    }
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
        Change::LegacyRename => {
            // Reuse the old names so a rewritten view returns the wrong row.
            writer
                .execute(
                    "PRAGMA legacy_alter_table=ON; BEGIN EXCLUSIVE;
                     ALTER TABLE main.t RENAME TO renamed;
                     ALTER TABLE aux.t RENAME TO renamed;
                     CREATE TABLE main.t(k TEXT);
                     INSERT INTO main.t VALUES('replacement-main');
                     CREATE TABLE aux.t(k TEXT);
                     INSERT INTO aux.t VALUES('replacement-aux')",
                )
                .unwrap();
            None
        }
        Change::QuotedColumn => {
            // Rename to the spelling of the string used by both expressions.
            writer
                .execute(
                    "BEGIN EXCLUSIVE;
                     ALTER TABLE main.q RENAME COLUMN x TO suffix;
                     ALTER TABLE aux.q RENAME COLUMN x TO suffix;
                     UPDATE main.q SET suffix='new-main';
                     UPDATE aux.q SET suffix='new-aux'",
                )
                .unwrap();
            None
        }
        Change::DropColumn => {
            writer
                .execute(
                    "BEGIN EXCLUSIVE;
                     ALTER TABLE main.q DROP COLUMN extra;
                     ALTER TABLE aux.q DROP COLUMN extra;
                     UPDATE main.q SET x='new-main';
                     UPDATE aux.q SET x='new-aux'",
                )
                .unwrap();
            None
        }
        Change::ViewTrigger => {
            writer
                .execute(
                    "BEGIN EXCLUSIVE;
                     ALTER TABLE main.q DROP COLUMN extra;
                     ALTER TABLE aux.q RENAME x TO tag;
                     INSERT INTO main.q VALUES('new-main');
                     INSERT INTO aux.q VALUES('new-aux',21)",
                )
                .unwrap();
            None
        }
        Change::WritableSchema => {
            writer
                .execute(
                    "BEGIN EXCLUSIVE;
                     UPDATE main.t SET k='new-main',v=v+1 WHERE id=1;
                     UPDATE aux.t SET k='new-aux',v=v+1 WHERE id=1;
                     PRAGMA writable_schema=ON;
                     UPDATE main.sqlite_schema
                        SET sql='CREATE TABLE t(id INTEGER PRIMARY KEY, k TEXT, v INTEGER DEFAULT 17)'
                        WHERE name='t';
                     UPDATE aux.sqlite_schema
                        SET sql='CREATE TABLE t(id INTEGER PRIMARY KEY, k TEXT, v INTEGER DEFAULT 38)'
                        WHERE name='t';
                     PRAGMA main.schema_version=501;
                     PRAGMA aux.schema_version=502;
                     PRAGMA writable_schema=RESET",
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
    let edited = change == Change::WritableSchema && expected == Outcome::Commit;
    let rows_changed = tables_changed || edited;
    let renamed = change == Change::LegacyRename && expected == Outcome::Commit;
    let table = if renamed { "renamed" } else { "t" };
    if change == Change::LegacyRename {
        verify("PRAGMA legacy_alter_table", json!([[0]]));
    }
    let mode = if change == Change::Journal && expected == Outcome::Commit {
        "wal"
    } else {
        "delete"
    };
    for (schema, value, marker) in [("main", 10, 1), ("aux", 20, 2)] {
        verify(&format!("PRAGMA {schema}.journal_mode"), json!([[mode]]));
        if change == Change::WritableSchema {
            verify("PRAGMA writable_schema", json!([[0]]));
            let version = if edited { 500 + marker } else { 2 };
            verify(
                &format!("PRAGMA {schema}.schema_version"),
                json!([[version]]),
            );
            let default = if !edited {
                ""
            } else if schema == "main" {
                " DEFAULT 17"
            } else {
                " DEFAULT 38"
            };
            let sql = format!("CREATE TABLE t(id INTEGER PRIMARY KEY, k TEXT, v INTEGER{default})");
            verify(
                &format!("SELECT sql FROM {schema}.sqlite_schema WHERE name='t'"),
                json!([[sql]]),
            );
        }
        let key = format!("{}-{schema}", if rows_changed { "new" } else { "old" });
        let row = json!([[1, key, value + i32::from(rows_changed)]]);
        for index in ["INDEXED BY by_k", "NOT INDEXED"] {
            verify(
                &format!("SELECT id,k,v FROM {schema}.{table} {index} ORDER BY k"),
                row.clone(),
            );
        }
        if change == Change::LegacyRename {
            let visible = if renamed {
                format!("replacement-{schema}")
            } else {
                key
            };
            verify(
                &format!("SELECT k FROM {schema}.lookup"),
                json!([[visible]]),
            );
            verify(
                &format!("SELECT sql FROM {schema}.sqlite_schema WHERE name='lookup'"),
                json!([["CREATE VIEW lookup AS SELECT k FROM t"]]),
            );
            verify(
                &format!("SELECT tbl_name FROM {schema}.sqlite_schema WHERE name='by_k'"),
                json!([[table]]),
            );
            verify(
                &format!("SELECT count(*) FROM {schema}.sqlite_schema WHERE name='renamed'"),
                json!([[i32::from(renamed)]]),
            );
        }
        if change == Change::ViewTrigger {
            let committed = expected == Outcome::Commit;
            let column = if committed && schema == "aux" {
                "tag"
            } else {
                "x"
            };
            let literal = if committed { "'tag'" } else { r#""tag""# };
            let view = format!("CREATE VIEW v AS SELECT {column}||{literal} AS val FROM q");
            let trigger = format!(
                "CREATE TRIGGER tr AFTER INSERT ON q BEGIN INSERT INTO audit VALUES(new.{column}||{literal}); END"
            );
            verify(
                &format!(
                    "SELECT sql FROM {schema}.sqlite_schema WHERE name IN ('tr','v') ORDER BY name"
                ),
                json!([[trigger], [view]]),
            );
            let old = format!("old-{schema}tag");
            let new = format!("new-{schema}tag");
            let rows = if committed {
                json!([[old], [new]])
            } else {
                json!([[old]])
            };
            verify(
                &format!("SELECT val FROM {schema}.v ORDER BY val DESC"),
                rows.clone(),
            );
            verify(
                &format!("SELECT val FROM {schema}.audit ORDER BY rowid"),
                rows,
            );
        }
        if matches!(change, Change::QuotedColumn | Change::DropColumn) {
            let (column, prefix, index_sql, table_sql) = if change == Change::DropColumn {
                if expected == Outcome::Commit {
                    (
                        "x",
                        "new",
                        "CREATE INDEX by_suffix ON q(x||'suffix')",
                        "CREATE TABLE q(x TEXT CHECK(x<>'bad'),y TEXT AS (x||'suffix') STORED)",
                    )
                } else {
                    verify(&format!("SELECT extra FROM {schema}.q"), json!([[value]]));
                    (
                        "x",
                        "old",
                        r#"CREATE INDEX by_suffix ON q(x||"suffix")"#,
                        r#"CREATE TABLE q(x TEXT CHECK(x<>"bad"),extra,y TEXT AS (x||"suffix") STORED)"#,
                    )
                }
            } else if expected == Outcome::Commit {
                (
                    "suffix",
                    "new",
                    "CREATE INDEX by_suffix ON q(suffix||'suffix')",
                    "CREATE TABLE q(suffix TEXT CHECK(suffix<>'bad'),y TEXT AS (suffix||'suffix') STORED)",
                )
            } else {
                (
                    "x",
                    "old",
                    r#"CREATE INDEX by_suffix ON q(x||"suffix")"#,
                    r#"CREATE TABLE q(x TEXT CHECK(x<>"bad"),y TEXT AS (x||"suffix") STORED)"#,
                )
            };
            verify(
                &format!("SELECT sql FROM {schema}.sqlite_schema WHERE tbl_name='q' ORDER BY name"),
                json!([[index_sql], [table_sql]]),
            );
            let original = format!("{prefix}-{schema}");
            let generated = format!("{original}suffix");
            for scan in ["INDEXED BY by_suffix", "NOT INDEXED"] {
                verify(
                    &format!("SELECT {column},y FROM {schema}.q {scan} WHERE {column}||'suffix'='{generated}'"),
                    json!([[original, generated]]),
                );
            }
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
        .execute(format!(
            "BEGIN EXCLUSIVE; UPDATE main.{table} SET v=v+2; UPDATE aux.{table} SET v=v+2; COMMIT"
        ))
        .unwrap();
    resolve_original(&db, id, expected);
    if change == Change::ViewTrigger {
        let aux_column = if expected == Outcome::Commit {
            "tag"
        } else {
            "x"
        };
        fresh
            .execute(format!(
                "BEGIN EXCLUSIVE;
                 INSERT INTO main.q(x) VALUES('again-main');
                 INSERT INTO aux.q({aux_column}) VALUES('again-aux');
                 COMMIT"
            ))
            .unwrap();
        for schema in ["main", "aux"] {
            verify(
                &format!("SELECT val FROM {schema}.audit ORDER BY rowid DESC LIMIT 1"),
                json!([[format!("again-{schema}tag")]]),
            );
        }
    }
    let delta = i32::from(rows_changed) + 2;
    verify(
        &format!("SELECT a.v,b.v FROM main.{table} AS a JOIN aux.{table} AS b USING(id)"),
        json!([[10 + delta, 20 + delta]]),
    );
    if change == Change::WritableSchema {
        fresh
            .execute(
                "BEGIN EXCLUSIVE;
                 INSERT INTO main.t(id,k) VALUES(2,'again-main');
                 INSERT INTO aux.t(id,k) VALUES(2,'again-aux');
                 COMMIT",
            )
            .unwrap();
        verify(
            "SELECT a.v,b.v FROM main.t AS a JOIN aux.t AS b USING(id) WHERE a.id=2",
            if edited {
                json!([[17, 38]])
            } else {
                json!([[null, null]])
            },
        );
    }
}
