//! Logical allocation controls and transaction ownership through SQL.
use super::*;
use mako_sql::{JournalPolicy, StepResult};

fn replay(name: &str) {
    super::attachment_matrix::replay_fixture(
        include_str!("../fixtures/main_page_histories.json"),
        name,
    );
}

#[test]
fn sqlite_connection_local_limit_and_foreign_growth() {
    replay("connection-local-limit-and-foreign-growth");
}

#[test]
fn sqlite_full_aborts_the_entire_transaction() {
    replay("full-aborts-the-entire-transaction");
}

#[test]
fn sqlite_free_pages_reused_under_the_limit() {
    replay("free-pages-reused-under-the-limit");
}

#[test]
fn sqlite_argument_bounds() {
    replay("argument-bounds");
}

#[test]
fn sqlite_argument_token_conversion() {
    replay("argument-token-conversion");
}

#[test]
fn sqlite_catalog_limits_and_global_full_rollback() {
    replay("catalog-limits-and-global-full-rollback");
}

#[test]
fn sqlite_readonly_local_limit_and_attachment_reuse() {
    replay("readonly-local-limit-and-attachment-reuse");
}

#[test]
fn sqlite_limit_and_usage_savepoint_undo() {
    replay("limit-and-usage-savepoint-undo");
}

#[test]
fn sqlite_full_rolls_back_trigger_and_returning() {
    replay("full-rolls-back-trigger-and-returning");
}

fn count(conn: &Connection, sql: &str) -> u32 {
    query(conn, sql)[0][0].as_u64().unwrap().try_into().unwrap()
}

#[test]
fn sql_capacity_reads_keep_the_original_view_and_setters_execute_at_step() {
    let db = database();
    let a = db.connect().unwrap();
    let b = db.connect().unwrap();
    a.execute("BEGIN").unwrap();
    assert_eq!(count(&a, "PRAGMA page_count"), 0);
    b.execute("CREATE TABLE t(v)").unwrap();
    assert_eq!(count(&a, "PRAGMA page_count"), 0);
    a.execute("ROLLBACK").unwrap();
    assert_eq!(count(&a, "SELECT page_count FROM pragma_page_count"), 2);
    let mut setter = a.prepare("PRAGMA max_page_count=3").unwrap();
    assert_eq!(count(&a, "PRAGMA max_page_count"), 4294967294);
    assert!(matches!(setter.step().unwrap(), StepResult::Row));
    assert_eq!(count(&a, "PRAGMA max_page_count"), 3);
    setter.reset().unwrap();
    drop(setter);
    assert_eq!(count(&a, "PRAGMA max_page_count"), 3);
    assert_eq!(count(&b, "PRAGMA max_page_count"), 4294967294);
    assert_clean(&a);
}

#[test]
fn sql_capacity_unknown_commit_fences_prepared_controls_and_keeps_original_identity() {
    let db = database();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE t(v); PRAGMA max_page_count=8")
        .unwrap();
    let mut count_query = conn.prepare("PRAGMA page_count").unwrap();
    let mut limit = conn.prepare("PRAGMA max_page_count=2").unwrap();
    conn.execute("BEGIN; INSERT INTO t VALUES(zeroblob(8192))")
        .unwrap();
    mako_kv::runtime::drop_next_commit_reply();
    assert!(conn.execute("COMMIT").is_err());
    let failure = conn.last_storage_error().unwrap();
    assert_eq!(failure.kind(), mako_kv::ErrorKind::UnknownCommit);
    let id = failure.transaction_id().unwrap();
    assert!(count_query.step().is_err());
    assert!(limit.step().is_err());
    for sql in [
        "PRAGMA page_count",
        "PRAGMA max_page_count",
        "PRAGMA max_page_count=100",
        "PRAGMA freelist_count",
    ] {
        assert!(conn.prepare(sql).is_err(), "{sql}");
        assert_eq!(
            conn.last_storage_error().unwrap().transaction_id(),
            Some(id)
        );
    }
    assert_eq!(db.resolve(id).unwrap(), Outcome::Commit);
    assert!(limit.step().is_err());
    let check = db.connect().unwrap();
    assert_eq!(
        query(&check, "SELECT count(*),length(v) FROM t"),
        vec![vec![json!(1), json!(8192)]]
    );
    assert!(count(&check, "PRAGMA page_count") > 2);
    assert_eq!(count(&check, "PRAGMA max_page_count"), 4294967294);
    assert_clean(&check);
}

#[test]
fn sql_capacity_restart_preserves_allocation_and_free_space_but_resets_local_limit() {
    let cluster = Arc::new(support::Cluster::new_sql());
    let db = Database::new(cluster.clone(), 1, [7; 16]);
    db.initialize_with_policy(JournalPolicy::Rollback).unwrap();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE t(v); INSERT INTO t VALUES(zeroblob(16384))")
        .unwrap();
    let allocated = count(&conn, "PRAGMA page_count");
    assert!(allocated > 2);
    assert_eq!(
        count(&conn, &format!("PRAGMA max_page_count={allocated}")),
        allocated
    );
    conn.execute("DELETE FROM t").unwrap();
    let free = count(&conn, "PRAGMA freelist_count");
    assert!(free > 0);
    conn.execute("BEGIN; INSERT INTO t VALUES(zeroblob(8192)); ROLLBACK")
        .unwrap();
    assert_eq!(count(&conn, "PRAGMA freelist_count"), free);
    drop(conn);
    drop(db);
    let cluster = match Arc::try_unwrap(cluster) {
        Ok(cluster) => Arc::new(cluster.reopen()),
        Err(_) => panic!("closed capacity handles retained the runtime"),
    };
    let db = Database::new(cluster, 1, [7; 16]);
    db.initialize_with_policy(JournalPolicy::Rollback).unwrap();
    let conn = db.connect().unwrap();
    assert_eq!(count(&conn, "PRAGMA page_count"), allocated);
    assert_eq!(count(&conn, "PRAGMA freelist_count"), free);
    assert_eq!(count(&conn, "PRAGMA max_page_count"), 4294967294);
    count(&conn, &format!("PRAGMA max_page_count={allocated}"));
    conn.execute("INSERT INTO t VALUES(zeroblob(16384))")
        .unwrap();
    assert_eq!(count(&conn, "PRAGMA page_count"), allocated);
    assert_eq!(count(&conn, "PRAGMA freelist_count"), 0);
    assert_clean(&conn);
}

#[test]
fn sqlite_first_write_full_preserves_local_geometry() {
    replay("first-write-full-preserves-local-geometry");
}
