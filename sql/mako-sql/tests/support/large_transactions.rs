use super::*;
use mako_sql::StepResult;

#[test]
fn sql_large_statements_preserve_savepoints_visibility_and_failed_statement_undo() {
    let started = std::time::Instant::now();
    let db = database();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE t(id INTEGER PRIMARY KEY, value INTEGER)")
        .unwrap();
    let peer = db.connect().unwrap();
    peer.execute("BEGIN").unwrap();
    assert_eq!(query(&peer, "SELECT count(*) FROM t"), vec![vec![json!(0)]]);
    conn.execute("BEGIN; INSERT INTO t VALUES(1,1); SAVEPOINT large")
        .unwrap();
    let insert = "WITH RECURSIVE n(x) AS (VALUES(2) UNION ALL SELECT x+1 FROM n WHERE x<5001) INSERT INTO t SELECT x,x FROM n";
    conn.execute(insert).unwrap();
    progress(started, "first 5000 private rows inserted");
    assert_eq!(
        query(&conn, "SELECT count(*) FROM t"),
        vec![vec![json!(5001)]]
    );
    assert_eq!(query(&peer, "SELECT count(*) FROM t"), vec![vec![json!(0)]]);
    conn.execute("ROLLBACK TO large; RELEASE large").unwrap();
    progress(started, "savepoint restored");
    assert_eq!(
        query(&conn, "SELECT * FROM t"),
        vec![vec![json!(1), json!(1)]]
    );
    conn.execute(insert).unwrap();
    conn.execute("COMMIT").unwrap();
    progress(started, "5001 rows committed");
    assert_eq!(query(&peer, "SELECT count(*) FROM t"), vec![vec![json!(0)]]);
    peer.execute("ROLLBACK").unwrap();
    assert_eq!(
        query(&peer, "SELECT count(*) FROM t"),
        vec![vec![json!(5001)]]
    );

    conn.execute("BEGIN; INSERT INTO t VALUES(6000,6000)")
        .unwrap();
    let error = conn.execute("WITH RECURSIVE n(x) AS (VALUES(7000) UNION ALL SELECT x+1 FROM n WHERE x<12000) INSERT INTO t SELECT x,x FROM n UNION ALL SELECT 1,99").unwrap_err();
    assert_eq!(error.sqlite_extended_result_code(), 1555, "{error}");
    progress(started, "late uniqueness failure rolled back");
    assert!(!conn.get_auto_commit());
    assert_eq!(
        query(&conn, "SELECT count(*), max(id) FROM t"),
        vec![vec![json!(5002), json!(6000)]]
    );
    assert_eq!(
        query(&peer, "SELECT count(*) FROM t"),
        vec![vec![json!(5001)]]
    );
    conn.execute("COMMIT; CREATE INDEX by_value ON t(value)")
        .unwrap();
    progress(started, "index created");
    assert_eq!(
        query(
            &peer,
            "SELECT count(*), max(value) FROM t INDEXED BY by_value"
        ),
        vec![vec![json!(5002), json!(6000)]]
    );
    progress(started, "index results checked");
    assert_eq!(
        query(&peer, "PRAGMA integrity_check"),
        vec![vec![json!("ok")]]
    );
    progress(started, "integrity checked");
}

#[test]
fn sql_large_statement_in_a_suspended_journal_transition_uses_the_same_budget() {
    let started = std::time::Instant::now();
    let db = database();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE t(id INTEGER PRIMARY KEY)")
        .unwrap();
    let mut transition = conn.prepare("PRAGMA journal_mode=delete").unwrap();
    assert!(matches!(transition.step().unwrap(), StepResult::Row));
    assert_eq!(
        transition.row().unwrap().get::<String>(0).unwrap(),
        "delete"
    );
    conn.execute("WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<5000) INSERT INTO t SELECT x FROM n").unwrap();
    progress(started, "5000 rows inserted during journal transition");
    assert!(matches!(transition.step().unwrap(), StepResult::Done));
    drop(transition);
    drop(conn);
    let reopened = db.connect().unwrap();
    progress(
        started,
        "journal transition completed and connection reopened",
    );
    assert_eq!(
        query(&reopened, "SELECT count(*), max(id) FROM t"),
        vec![vec![json!(5000), json!(5000)]]
    );
    assert_eq!(
        query(&reopened, "PRAGMA journal_mode"),
        vec![vec![json!("delete")]]
    );
    progress(started, "reopened rows and journal policy checked");
    assert_eq!(
        query(&reopened, "PRAGMA integrity_check"),
        vec![vec![json!("ok")]]
    );
    progress(started, "integrity checked");
}

fn progress(started: std::time::Instant, stage: &str) {
    eprintln!(
        "large transaction: {stage}; elapsed {:?}",
        started.elapsed()
    );
}
