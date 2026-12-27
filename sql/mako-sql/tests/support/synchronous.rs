//! Connection safety settings preserve the runtime's durable commit authority.
use super::*;
use mako_sql::JournalPolicy;

fn restart_preserves_commits(policy: JournalPolicy) {
    let cluster = Arc::new(support::Cluster::new_sql());
    let db = Database::new(cluster.clone(), 1, [7; 16]);
    db.initialize_with_policy(policy).unwrap();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE t(k INTEGER PRIMARY KEY,v INTEGER); CREATE INDEX by_v ON t(v)")
        .unwrap();
    for (level, value) in [("OFF", 0), ("NORMAL", 1), ("FULL", 2), ("EXTRA", 3)] {
        conn.execute(format!("PRAGMA synchronous={level}")).unwrap();
        assert_eq!(query(&conn, "PRAGMA synchronous"), vec![vec![json!(value)]]);
        conn.execute(format!(
            "BEGIN; INSERT INTO t VALUES({value},{value}+10); COMMIT"
        ))
        .unwrap();
        conn.execute("BEGIN; UPDATE t SET v=99; ROLLBACK").unwrap();
    }
    drop(conn);
    drop(db);
    let cluster = match Arc::try_unwrap(cluster) {
        Ok(cluster) => Arc::new(cluster.reopen()),
        Err(_) => panic!("closed synchronous handles retained the runtime"),
    };
    let db = Database::new(cluster, 1, [7; 16]);
    db.initialize_with_policy(policy).unwrap();
    let conn = db.connect().unwrap();
    assert_eq!(query(&conn, "PRAGMA synchronous"), vec![vec![json!(2)]]);
    let expected: Vec<Vec<Value>> = (0..4).map(|k| vec![json!(k), json!(k + 10)]).collect();
    assert_eq!(query(&conn, "SELECT k,v FROM t ORDER BY k"), expected);
    assert_eq!(
        query(
            &conn,
            "SELECT k,v FROM t INDEXED BY by_v WHERE v>=10 ORDER BY v"
        ),
        expected
    );
    assert_clean(&conn);
}

#[test]
fn wal_restart() {
    restart_preserves_commits(JournalPolicy::Wal);
}

#[test]
fn rollback_restart() {
    restart_preserves_commits(JournalPolicy::Rollback);
}

fn unresolved_commit_stays_fenced(level: &str) {
    let db = database();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE t(k INTEGER PRIMARY KEY,v INTEGER UNIQUE)")
        .unwrap();
    conn.execute(format!("PRAGMA synchronous={level}")).unwrap();
    let mut getter = conn.prepare("PRAGMA synchronous").unwrap();
    conn.execute("BEGIN; INSERT INTO t VALUES(1,11)").unwrap();
    mako_kv::runtime::drop_next_commit_reply();
    assert!(conn.execute("COMMIT").is_err());
    let failure = conn.last_storage_error().unwrap();
    assert_eq!(failure.kind(), mako_kv::ErrorKind::UnknownCommit);
    let id = failure.transaction_id().unwrap();
    assert!(getter.step().is_err());
    for sql in [
        "PRAGMA synchronous",
        "PRAGMA synchronous=OFF",
        "PRAGMA synchronous=EXTRA",
    ] {
        assert!(conn.prepare(sql).is_err(), "{level}: {sql}");
        assert_eq!(
            conn.last_storage_error().unwrap().transaction_id(),
            Some(id)
        );
    }
    assert_eq!(db.resolve(id).unwrap(), Outcome::Commit);
    assert!(getter.step().is_err());
    assert_eq!(
        conn.last_storage_error().unwrap().transaction_id(),
        Some(id)
    );
    let check = db.connect().unwrap();
    assert_eq!(
        query(&check, "SELECT k,v FROM t"),
        vec![vec![json!(1), json!(11)]]
    );
    assert_eq!(
        query(&check, "SELECT k FROM t WHERE v=11"),
        vec![vec![json!(1)]]
    );
    assert_eq!(query(&check, "PRAGMA synchronous"), vec![vec![json!(2)]]);
    assert_clean(&check);
}

#[test]
fn off_unknown_commit() {
    unresolved_commit_stays_fenced("OFF");
}

#[test]
fn normal_unknown_commit() {
    unresolved_commit_stays_fenced("NORMAL");
}

#[test]
fn full_unknown_commit() {
    unresolved_commit_stays_fenced("FULL");
}

#[test]
fn extra_unknown_commit() {
    unresolved_commit_stays_fenced("EXTRA");
}
