//! SQL attachment execution uses configured catalogs and one transaction owner.
use super::*;
use mako_sql::JournalPolicy;

#[test]
fn sql_attached_tables_indexes_and_schema_share_commit_and_rollback() {
    let (database, auxiliary, _) = catalog_handles::fixture(JournalPolicy::Wal);
    let conn = database.connect().unwrap();
    conn.execute("ATTACH 'aux' AS aux; CREATE TABLE main.t(id INTEGER PRIMARY KEY,v TEXT); CREATE TABLE aux.t(id INTEGER PRIMARY KEY,v TEXT); CREATE INDEX aux.t_v ON t(v)").unwrap();
    conn.execute(
        "BEGIN; INSERT INTO main.t VALUES(1,'main'); INSERT INTO aux.t VALUES(2,'aux'); COMMIT",
    )
    .unwrap();
    assert_eq!(
        query(
            &conn,
            "SELECT main.t.v,aux.t.v FROM main.t CROSS JOIN aux.t"
        ),
        vec![vec![json!("main"), json!("aux")]]
    );
    assert_eq!(
        query(&conn, "SELECT id FROM aux.t INDEXED BY t_v WHERE v='aux'"),
        vec![vec![json!(2)]]
    );
    assert_eq!(
        query(&conn, "PRAGMA aux.integrity_check"),
        vec![vec![json!("ok")]]
    );
    conn.execute("BEGIN; UPDATE main.t SET v='private'; UPDATE aux.t SET v='private'; ALTER TABLE aux.t ADD COLUMN extra; ROLLBACK").unwrap();
    assert_eq!(
        query(&conn, "SELECT * FROM aux.t"),
        vec![vec![json!(2), json!("aux")]]
    );
    assert_eq!(
        query(&conn, "SELECT v FROM main.t"),
        vec![vec![json!("main")]]
    );
    let other = auxiliary.connect().unwrap();
    assert_eq!(
        query(&other, "SELECT * FROM t"),
        vec![vec![json!(2), json!("aux")]]
    );
}

#[test]
fn sql_attachment_after_savepoint_survives_rollback_and_reused_alias() {
    let (database, _, _) = catalog_handles::fixture(JournalPolicy::Wal);
    let conn = database.connect().unwrap();
    conn.execute("CREATE TABLE t(v); BEGIN; INSERT INTO t VALUES(1); SAVEPOINT s; ATTACH 'aux' AS aux; CREATE TABLE aux.discarded(v); INSERT INTO aux.discarded VALUES(2); ROLLBACK TO s").unwrap();
    assert!(query(
        &conn,
        "SELECT name FROM aux.sqlite_schema WHERE name='discarded'"
    )
    .is_empty());
    assert_eq!(query(&conn, "SELECT * FROM main.t"), vec![vec![json!(1)]]);
    conn.execute("RELEASE s; COMMIT; DETACH aux; ATTACH 'later' AS aux; CREATE TABLE aux.other(v); INSERT INTO aux.other VALUES(3)").unwrap();
    assert_eq!(
        query(&conn, "SELECT * FROM aux.other"),
        vec![vec![json!(3)]]
    );
    assert!(query(
        &conn,
        "SELECT name FROM aux.sqlite_schema WHERE name='discarded'"
    )
    .is_empty());
}

#[test]
fn sql_attachment_schema_probe_is_lazy_and_reprepare_preserves_parent_writes() {
    let (database, auxiliary, _) = catalog_handles::fixture(JournalPolicy::Wal);
    let peer = auxiliary.connect().unwrap();
    peer.execute("CREATE TABLE t(id INTEGER PRIMARY KEY,v); CREATE UNIQUE INDEX t_v ON t(v); INSERT INTO t VALUES(1,'before'); CREATE VIEW names AS SELECT v FROM t").unwrap();
    let conn = database.connect().unwrap();
    conn.execute("CREATE TABLE parent(v); ATTACH 'aux' AS aux; BEGIN; INSERT INTO parent VALUES('private'); SAVEPOINT before_aux").unwrap();
    peer.execute("ALTER TABLE t ADD COLUMN extra DEFAULT 7; UPDATE t SET v='after'")
        .unwrap();
    assert_eq!(
        query(&conn, "SELECT * FROM aux.t"),
        vec![vec![json!(1), json!("after"), json!(7)]]
    );
    conn.execute("ALTER TABLE aux.t ADD COLUMN transient; ROLLBACK TO before_aux")
        .unwrap();
    assert_eq!(
        query(&conn, "SELECT * FROM aux.t"),
        vec![vec![json!(1), json!("after"), json!(7)]]
    );
    assert_eq!(
        query(&conn, "SELECT * FROM aux.names"),
        vec![vec![json!("after")]]
    );
    assert_eq!(
        query(&conn, "SELECT * FROM parent"),
        vec![vec![json!("private")]]
    );
    conn.execute("RELEASE before_aux; COMMIT").unwrap();
}

#[test]
fn sql_duplicate_attachment_aliases_keep_independent_lazy_views() {
    let (database, auxiliary, _) = catalog_handles::fixture(JournalPolicy::Wal);
    let peer = auxiliary.connect().unwrap();
    peer.execute("CREATE TABLE t(v); INSERT INTO t VALUES(1)")
        .unwrap();
    let conn = database.connect().unwrap();
    conn.execute("ATTACH 'aux' AS first; ATTACH 'aux' AS second; BEGIN")
        .unwrap();
    assert_eq!(query(&conn, "SELECT * FROM first.t"), vec![vec![json!(1)]]);
    peer.execute("UPDATE t SET v=2").unwrap();
    assert_eq!(query(&conn, "SELECT * FROM second.t"), vec![vec![json!(2)]]);
    assert_eq!(query(&conn, "SELECT * FROM first.t"), vec![vec![json!(1)]]);
    conn.execute("ROLLBACK").unwrap();
    assert_eq!(query(&conn, "SELECT * FROM first.t"), vec![vec![json!(2)]]);
}

#[test]
fn sql_attachment_statement_abort_preserves_other_catalog_effects() {
    let (database, _, _) = catalog_handles::fixture(JournalPolicy::Wal);
    let conn = database.connect().unwrap();
    conn.execute("ATTACH 'aux' AS aux; CREATE TABLE main.t(v); CREATE TABLE aux.t(v UNIQUE); INSERT INTO aux.t VALUES(1); BEGIN; INSERT INTO main.t VALUES(10); CREATE TABLE main.kept(v)").unwrap();
    let error = conn.execute("INSERT INTO aux.t VALUES(2),(1)").unwrap_err();
    assert_eq!(error.sqlite_extended_result_code(), 2067);
    assert_eq!(query(&conn, "SELECT * FROM main.t"), vec![vec![json!(10)]]);
    assert_eq!(query(&conn, "SELECT * FROM aux.t"), vec![vec![json!(1)]]);
    assert_eq!(
        query(
            &conn,
            "SELECT name FROM main.sqlite_schema WHERE name='kept'"
        ),
        vec![vec![json!("kept")]]
    );
    conn.execute("INSERT INTO aux.t VALUES(3); COMMIT").unwrap();
    assert_eq!(
        query(&conn, "SELECT * FROM aux.t ORDER BY v"),
        vec![vec![json!(1)], vec![json!(3)]]
    );
}

#[test]
fn sql_rollback_of_attached_schema_preserves_unrelated_main_cursor() {
    let (database, _, _) = catalog_handles::fixture(JournalPolicy::Wal);
    let conn = database.connect().unwrap();
    conn.execute(
        "ATTACH 'aux' AS aux; CREATE TABLE main.t(v); INSERT INTO main.t VALUES(1),(2),(3)",
    )
    .unwrap();
    let mut cursor = conn.prepare("SELECT v FROM main.t ORDER BY rowid").unwrap();
    assert!(matches!(cursor.step().unwrap(), mako_sql::StepResult::Row));
    conn.execute(
        "BEGIN; CREATE TABLE aux.discarded(v); INSERT INTO aux.discarded VALUES(9); ROLLBACK",
    )
    .unwrap();
    assert!(matches!(cursor.step().unwrap(), mako_sql::StepResult::Row));
    assert_eq!(cursor.row().unwrap().get::<i64>(0).unwrap(), 2);
    assert!(matches!(cursor.step().unwrap(), mako_sql::StepResult::Row));
    assert_eq!(cursor.row().unwrap().get::<i64>(0).unwrap(), 3);
    assert!(matches!(cursor.step().unwrap(), mako_sql::StepResult::Done));
    assert!(query(
        &conn,
        "SELECT name FROM aux.sqlite_schema WHERE name='discarded'"
    )
    .is_empty());
}

#[test]
fn sql_attachment_names_readonly_and_detach_use_catalog_identity() {
    let (database, auxiliary, _) = catalog_handles::fixture(JournalPolicy::Wal);
    let peer = auxiliary.connect().unwrap();
    peer.execute("CREATE TABLE t(v); INSERT INTO t VALUES(1)")
        .unwrap();
    let readonly = database.connect_readonly().unwrap();
    readonly.execute("ATTACH 'aux' AS aux").unwrap();
    assert_eq!(
        query(&readonly, "SELECT * FROM aux.t"),
        vec![vec![json!(1)]]
    );
    assert_eq!(
        readonly
            .execute("INSERT INTO aux.t VALUES(2)")
            .unwrap_err()
            .sqlite_result_code(),
        8
    );
    drop(readonly);
    let conn = database.connect().unwrap();
    conn.execute("CREATE TABLE main.t(v); ATTACH 'aux' AS \"Aux Space\"")
        .unwrap();
    assert_eq!(
        query(&conn, "SELECT * FROM \"Aux Space\".t"),
        vec![vec![json!(1)]]
    );
    assert!(conn.execute("ATTACH 'aux' AS \"aux space\"").is_err());
    conn.execute("BEGIN; INSERT INTO main.t VALUES(2); DETACH \"Aux Space\"; ATTACH 'aux' AS \"Aux Space\"; INSERT INTO \"Aux Space\".t VALUES(3); COMMIT").unwrap();
    assert_eq!(
        query(&conn, "SELECT * FROM \"Aux Space\".t ORDER BY rowid"),
        vec![vec![json!(1)], vec![json!(3)]]
    );
}

#[test]
fn sql_attachment_journal_dirty_history_and_page_size_are_per_catalog() {
    let (database, auxiliary, _) = catalog_handles::fixture(JournalPolicy::Rollback);
    database
        .connect()
        .unwrap()
        .execute("PRAGMA journal_mode=WAL")
        .unwrap();
    let conn = database.connect().unwrap();
    conn.execute("ATTACH 'aux' AS aux; PRAGMA main.page_size=8192; PRAGMA aux.page_size=16384")
        .unwrap();
    assert_eq!(
        query(&conn, "PRAGMA main.page_size"),
        vec![vec![json!(4096)]]
    );
    assert_eq!(
        query(&conn, "PRAGMA aux.page_size"),
        vec![vec![json!(16384)]]
    );
    conn.execute("BEGIN; PRAGMA main.user_version=10").unwrap();
    assert_eq!(
        query(&conn, "PRAGMA aux.journal_mode=MEMORY"),
        vec![vec![json!("memory")]]
    );
    assert_eq!(
        query(&conn, "PRAGMA main.journal_mode=OFF"),
        vec![vec![json!("wal")]]
    );
    conn.execute("SAVEPOINT dirty; PRAGMA aux.user_version=20; ROLLBACK TO dirty")
        .unwrap();
    assert_eq!(
        query(&conn, "PRAGMA aux.journal_mode=PERSIST"),
        vec![vec![json!("memory")]]
    );
    conn.execute("ROLLBACK").unwrap();
    assert_eq!(
        query(&conn, "PRAGMA main.user_version"),
        vec![vec![json!(0)]]
    );
    assert_eq!(
        query(&conn, "PRAGMA aux.user_version"),
        vec![vec![json!(0)]]
    );
    assert_eq!(
        query(&conn, "PRAGMA aux.journal_mode"),
        vec![vec![json!("memory")]]
    );
    conn.execute("BEGIN; PRAGMA main.user_version=1; PRAGMA aux.user_version=2; COMMIT")
        .unwrap();
    assert_eq!(
        query(&auxiliary.connect().unwrap(), "PRAGMA page_size"),
        vec![vec![json!(16384)]]
    );
}

#[test]
fn sql_duplicate_catalog_explicit_reservation_fails_without_leaving_transaction() {
    let (database, _, _) = catalog_handles::fixture(JournalPolicy::Wal);
    let conn = database.connect().unwrap();
    conn.execute("ATTACH 'self' AS duplicate").unwrap();
    for sql in ["BEGIN IMMEDIATE", "BEGIN EXCLUSIVE"] {
        assert_eq!(conn.execute(sql).unwrap_err().sqlite_result_code(), 5);
        assert!(conn.get_auto_commit());
    }
    conn.execute("DETACH duplicate; BEGIN IMMEDIATE; PRAGMA main.user_version=3; COMMIT")
        .unwrap();
    assert_eq!(
        query(&conn, "PRAGMA main.user_version"),
        vec![vec![json!(3)]]
    );
}

#[test]
fn sql_attachment_lost_commit_fences_both_catalogs_and_resolves_one_outcome() {
    let (database, auxiliary, _) = catalog_handles::fixture(JournalPolicy::Wal);
    let conn = database.connect().unwrap();
    conn.execute("ATTACH 'aux' AS aux; BEGIN; CREATE TABLE main.kept(v); CREATE TABLE aux.kept(v); INSERT INTO main.kept VALUES(10); INSERT INTO aux.kept VALUES(20)").unwrap();
    mako_kv::runtime::drop_next_commit_reply();
    assert!(conn.execute("COMMIT").is_err());
    let failure = conn.last_storage_error().unwrap();
    assert_eq!(failure.kind(), mako_kv::ErrorKind::UnknownCommit);
    let id = failure.transaction_id().unwrap();
    for sql in [
        "SELECT * FROM main.kept",
        "SELECT * FROM aux.kept",
        "ROLLBACK",
        "DETACH aux",
    ] {
        assert!(conn.execute(sql).is_err());
        assert_eq!(
            conn.last_storage_error().unwrap().transaction_id(),
            Some(id)
        );
    }
    assert_eq!(database.resolve(id).unwrap(), Outcome::Commit);
    assert_eq!(
        query(&database.connect().unwrap(), "SELECT * FROM kept"),
        vec![vec![json!(10)]]
    );
    assert_eq!(
        query(&auxiliary.connect().unwrap(), "SELECT * FROM kept"),
        vec![vec![json!(20)]]
    );
}

#[test]
fn sql_attachment_detach_requires_unused_catalog_and_unknown_names_preserve_parent() {
    let (database, _, _) = catalog_handles::fixture(JournalPolicy::Wal);
    let conn = database.connect().unwrap();
    conn.execute(
        "ATTACH 'aux' AS aux; CREATE TABLE main.t(v); BEGIN; INSERT INTO main.t VALUES(1)",
    )
    .unwrap();
    assert!(conn.execute("ATTACH 'unconfigured.db' AS unknown").is_err());
    assert_eq!(query(&conn, "SELECT * FROM main.t"), vec![vec![json!(1)]]);
    conn.execute("DETACH aux; ATTACH 'aux' AS aux").unwrap();
    assert_eq!(
        query(&conn, "PRAGMA aux.user_version"),
        vec![vec![json!(0)]]
    );
    assert!(conn.execute("DETACH aux").is_err());
    conn.execute("COMMIT; DETACH aux").unwrap();
    assert_eq!(query(&conn, "SELECT * FROM main.t"), vec![vec![json!(1)]]);
}

fn unread_main_after_attached_access(policy: JournalPolicy) {
    let (database, auxiliary, _) = catalog_handles::fixture(policy);
    let peer = database.connect().unwrap();
    peer.execute("CREATE TABLE t(v); INSERT INTO t VALUES(10)")
        .unwrap();
    auxiliary.connect().unwrap().execute("CREATE TABLE t(v); INSERT INTO t VALUES(20); CREATE TRIGGER old_trigger AFTER INSERT ON t BEGIN SELECT 1; END").unwrap();
    for sql in [
        "SELECT count(*) FROM aux.t",
        "SELECT * FROM aux.t WHERE 0",
        "SELECT * FROM aux.t LIMIT 0",
        "PRAGMA aux.user_version",
        "PRAGMA aux.user_version=2",
        "ALTER TABLE aux.t ADD COLUMN x",
        "CREATE INDEX aux.t_v ON t(v)",
        "CREATE TRIGGER aux.added AFTER INSERT ON t BEGIN SELECT 1; END",
        "DROP TRIGGER aux.old_trigger",
        "ANALYZE aux",
    ] {
        peer.execute("UPDATE t SET v=10").unwrap();
        let conn = database.connect().unwrap();
        conn.execute("ATTACH 'aux' AS aux; BEGIN").unwrap();
        conn.execute(sql)
            .unwrap_or_else(|error| panic!("{sql}: {error:?}"));
        peer.execute("UPDATE t SET v=30")
            .unwrap_or_else(|error| panic!("main captured by {sql}: {error:?}"));
        assert_eq!(
            query(&conn, "SELECT * FROM main.t"),
            vec![vec![json!(30)]],
            "main captured by {sql}"
        );
        conn.execute("ROLLBACK").unwrap();
    }
}

#[test]
fn sql_attached_reads_pragmas_and_schema_keep_main_unread_in_delete_mode() {
    unread_main_after_attached_access(JournalPolicy::Rollback);
}

#[test]
fn sql_attached_reads_pragmas_and_schema_keep_main_unread_in_wal_mode() {
    unread_main_after_attached_access(JournalPolicy::Wal);
}
