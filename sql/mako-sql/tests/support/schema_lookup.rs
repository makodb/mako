//! Preparation probes preserve lazy data capture and the original SQL owner.
use super::*;
use mako_sql::JournalPolicy;

#[test]
fn sql_prepare_discovers_new_attached_table_without_capturing_data() {
    let (database, auxiliary, _) = catalog_handles::fixture(JournalPolicy::Wal);
    let conn = database.connect().unwrap();
    conn.execute(
        "CREATE TABLE parent(v); ATTACH 'aux' AS aux; BEGIN; INSERT INTO parent VALUES(1)",
    )
    .unwrap();
    let peer = auxiliary.connect().unwrap();
    peer.execute("CREATE TABLE late(v); INSERT INTO late VALUES(2)")
        .unwrap();
    let mut statement = conn.prepare("SELECT * FROM aux.late").unwrap();
    peer.execute("UPDATE late SET v=3").unwrap();
    assert!(matches!(
        statement.step().unwrap(),
        mako_sql::StepResult::Row
    ));
    assert_eq!(statement.row().unwrap().get::<i64>(0).unwrap(), 3);
    assert!(matches!(
        statement.step().unwrap(),
        mako_sql::StepResult::Done
    ));
    assert_eq!(query(&conn, "SELECT * FROM parent"), vec![vec![json!(1)]]);
    conn.execute("ROLLBACK").unwrap();
    assert!(query(&conn, "SELECT * FROM parent").is_empty());
}

#[test]
fn sql_prepare_new_columns_and_indexes_stays_lazy_and_parent_rollback_is_private() {
    let (database, auxiliary, _) = catalog_handles::fixture(JournalPolicy::Wal);
    let peer = auxiliary.connect().unwrap();
    peer.execute("CREATE TABLE t(id INTEGER PRIMARY KEY,x); INSERT INTO t VALUES(1,10)")
        .unwrap();
    let conn = database.connect().unwrap();
    conn.execute(
        "CREATE TABLE parent(v); ATTACH 'aux' AS aux; BEGIN; INSERT INTO parent VALUES(1)",
    )
    .unwrap();
    peer.execute("ALTER TABLE t ADD COLUMN y DEFAULT 7; CREATE INDEX t_y ON t(y)")
        .unwrap();
    let mut statement = conn.prepare("SELECT y FROM aux.t INDEXED BY t_y").unwrap();
    peer.execute("UPDATE t SET y=8").unwrap();
    assert!(matches!(
        statement.step().unwrap(),
        mako_sql::StepResult::Row
    ));
    assert_eq!(statement.row().unwrap().get::<i64>(0).unwrap(), 8);
    assert!(matches!(
        statement.step().unwrap(),
        mako_sql::StepResult::Done
    ));
    conn.execute("ROLLBACK").unwrap();
    assert_eq!(query(&peer, "SELECT y FROM t"), vec![vec![json!(8)]]);
}

#[test]
fn sql_prepare_missing_table_respects_already_captured_attachment_view() {
    let (database, auxiliary, _) = catalog_handles::fixture(JournalPolicy::Wal);
    let peer = auxiliary.connect().unwrap();
    peer.execute("CREATE TABLE t(v); INSERT INTO t VALUES(1)")
        .unwrap();
    let conn = database.connect().unwrap();
    conn.execute(
        "CREATE TABLE parent(v); ATTACH 'aux' AS aux; BEGIN; INSERT INTO parent VALUES(10)",
    )
    .unwrap();
    assert_eq!(query(&conn, "SELECT * FROM aux.t"), vec![vec![json!(1)]]);
    peer.execute("CREATE TABLE late(v); UPDATE t SET v=2")
        .unwrap();
    assert!(conn.prepare("SELECT * FROM aux.late").is_err());
    assert_eq!(query(&conn, "SELECT * FROM aux.t"), vec![vec![json!(1)]]);
    assert_eq!(query(&conn, "SELECT * FROM parent"), vec![vec![json!(10)]]);
    conn.execute("ROLLBACK").unwrap();
    assert!(query(&conn, "SELECT * FROM aux.late").is_empty());
}

#[test]
fn sql_prepare_probe_lost_completion_fences_parent_without_committing_its_writes() {
    let (database, auxiliary, _) = catalog_handles::fixture(JournalPolicy::Wal);
    let conn = database.connect().unwrap();
    conn.execute(
        "CREATE TABLE parent(v); ATTACH 'aux' AS aux; BEGIN; INSERT INTO parent VALUES(1)",
    )
    .unwrap();
    let peer = auxiliary.connect().unwrap();
    peer.execute("CREATE TABLE late(v)").unwrap();
    mako_kv::runtime::drop_next_commit_reply();
    assert!(conn.prepare("SELECT * FROM aux.late").is_err());
    let failure = conn.last_storage_error().unwrap();
    assert_eq!(failure.kind(), mako_kv::ErrorKind::UnknownCommit);
    let id = failure.transaction_id().unwrap();
    assert_eq!(database.resolve(id).unwrap(), Outcome::Commit);
    assert!(conn.execute("SELECT * FROM parent").is_err());
    assert_eq!(
        conn.last_storage_error().unwrap().transaction_id(),
        Some(id)
    );
    assert!(query(&database.connect().unwrap(), "SELECT * FROM parent").is_empty());
    drop(conn);
    assert!(query(&database.connect().unwrap(), "SELECT * FROM parent").is_empty());
}

#[test]
fn sql_prepare_duplicate_aliases_preserves_each_captured_schema() {
    let (database, auxiliary, _) = catalog_handles::fixture(JournalPolicy::Wal);
    let peer = auxiliary.connect().unwrap();
    peer.execute("CREATE TABLE t(v); INSERT INTO t VALUES(1)")
        .unwrap();
    let conn = database.connect().unwrap();
    conn.execute("ATTACH 'aux' AS first; ATTACH 'aux' AS second; BEGIN")
        .unwrap();
    assert_eq!(query(&conn, "SELECT * FROM first.t"), vec![vec![json!(1)]]);
    peer.execute("CREATE TABLE late(v); INSERT INTO late VALUES(2); UPDATE t SET v=2")
        .unwrap();
    let mut statement = conn.prepare("SELECT * FROM second.late").unwrap();
    peer.execute("UPDATE late SET v=3").unwrap();
    assert!(matches!(
        statement.step().unwrap(),
        mako_sql::StepResult::Row
    ));
    assert_eq!(statement.row().unwrap().get::<i64>(0).unwrap(), 3);
    assert!(matches!(
        statement.step().unwrap(),
        mako_sql::StepResult::Done
    ));
    assert!(conn.prepare("SELECT * FROM first.late").is_err());
    assert_eq!(query(&conn, "SELECT * FROM first.t"), vec![vec![json!(1)]]);
    assert_eq!(query(&conn, "SELECT * FROM second.t"), vec![vec![json!(2)]]);
    conn.execute("ROLLBACK").unwrap();
    assert_eq!(
        query(&conn, "SELECT * FROM first.late"),
        vec![vec![json!(3)]]
    );
}

#[test]
fn sql_prepare_schema_adoption_survives_older_savepoint_and_undoes_private_ddl() {
    let (database, auxiliary, _) = catalog_handles::fixture(JournalPolicy::Wal);
    let conn = database.connect().unwrap();
    conn.execute("CREATE TABLE parent(v); ATTACH 'aux' AS aux; BEGIN; INSERT INTO parent VALUES(1); SAVEPOINT before_aux").unwrap();
    let peer = auxiliary.connect().unwrap();
    peer.execute("CREATE TABLE late(v); INSERT INTO late VALUES(2)")
        .unwrap();
    conn.execute("ALTER TABLE aux.late ADD COLUMN transient; INSERT INTO aux.late VALUES(3,4); ROLLBACK TO before_aux").unwrap();
    assert_eq!(query(&conn, "SELECT * FROM aux.late"), vec![vec![json!(2)]]);
    assert_eq!(query(&conn, "SELECT * FROM parent"), vec![vec![json!(1)]]);
    conn.execute("RELEASE before_aux; COMMIT").unwrap();
    assert_eq!(query(&peer, "SELECT * FROM late"), vec![vec![json!(2)]]);
}

#[test]
fn sql_prepare_schema_provider_reads_private_ddl_and_rejects_detached_handles() {
    let (database, _, _) = catalog_handles::fixture(JournalPolicy::Wal);
    let conn = database.connect().unwrap();
    conn.execute("BEGIN; CREATE TABLE private(v)").unwrap();
    let owner = conn.logical_owner_for_test();
    let schema = owner.prepare_schema().unwrap().unwrap();
    assert_eq!(schema.cookie, 1);
    assert_eq!(schema.records.len(), 1);
    conn.execute("ROLLBACK").unwrap();
    assert!(owner.prepare_schema().unwrap().unwrap().records.is_empty());
    let old = owner.prepare_attachment("aux").unwrap().publish().unwrap();
    old.detach().unwrap();
    assert!(old.prepare_schema().is_err());
    let fresh = owner.prepare_attachment("aux").unwrap().publish().unwrap();
    assert!(fresh.prepare_schema().unwrap().unwrap().records.is_empty());
    fresh.detach().unwrap();
}
