use super::*;
use mako_kv::{Bound, SqlScope};
use mako_sql::JournalPolicy;

#[test]
fn sql_integrity_private_writes_and_readonly_wal() {
    private_writes_and_readonly(JournalPolicy::Wal);
}

#[test]
fn sql_integrity_private_writes_and_readonly_rollback() {
    private_writes_and_readonly(JournalPolicy::Rollback);
}

#[test]
fn sql_integrity_uses_retained_view_and_reports_damaged_objects() {
    let cluster = Arc::new(support::Cluster::new_sql());
    let db = Database::new(cluster.clone(), 1, [7; 16]);
    db.initialize().unwrap();
    let conn = db.connect().unwrap();
    conn.execute(
        "CREATE TABLE t(id INTEGER PRIMARY KEY, v); INSERT INTO t VALUES(1,'one'),(2,'two'); CREATE TABLE healthy(x); INSERT INTO healthy VALUES(3)",
    )
    .unwrap();
    let old = db.connect_readonly().unwrap();
    old.execute("BEGIN; SELECT * FROM t").unwrap();
    let root = query(&conn, "SELECT rootpage FROM sqlite_schema WHERE name='t'")[0][0]
        .as_i64()
        .unwrap();
    let scope = mako_sql_storage::Database::new([7; 16]).scope_prefix();
    let mut raw = cluster
        .backend
        .begin_sql_scoped(SqlScope::new(1, scope.clone()).unwrap())
        .unwrap();
    let mut prefix = scope.clone();
    prefix.push(2);
    prefix.extend(root.to_be_bytes());
    let mut upper = prefix.clone();
    *upper.last_mut().unwrap() += 1;
    let rows = raw
        .scan(
            1,
            Bound::Included(prefix),
            Bound::Excluded(upper),
            false,
            100,
        )
        .unwrap();
    let value = rows.into_iter().find(|row| row.key[63] == 2).unwrap();
    raw.delete(1, &value.key).unwrap();
    raw.commit().unwrap();
    assert_clean(&old);
    for pragma in ["integrity_check", "quick_check"] {
        assert_eq!(
            query(&old, &format!("PRAGMA {pragma}('t')")),
            vec![vec![json!("ok")]]
        );
        assert_eq!(
            query(&conn, &format!("PRAGMA {pragma}('healthy')")),
            vec![vec![json!("ok")]]
        );
        assert_eq!(
            query(&conn, &format!("PRAGMA {pragma}('t')")),
            vec![vec![json!(
                "*** in database main ***\nmissing record value"
            )]]
        );
    }
    for pragma in ["integrity_check", "quick_check", "integrity_check(1)"] {
        let result = query(&conn, &format!("PRAGMA {pragma}"));
        assert_eq!(
            result,
            vec![vec![json!(
                "*** in database main ***\nmissing record value"
            )]]
        );
    }
    old.execute("COMMIT").unwrap();
    assert_eq!(
        query(&old, "PRAGMA integrity_check"),
        vec![vec![json!(
            "*** in database main ***\nmissing record value"
        )]]
    );
    let mut raw = cluster
        .backend
        .begin_sql_scoped(SqlScope::new(1, scope).unwrap())
        .unwrap();
    raw.put(1, &value.key, &value.value).unwrap();
    raw.commit().unwrap();
    // Malformed record headers and trailing payload must be diagnostics too.
    for damaged in [vec![0], vec![1, 99], vec![2, 0, 99], vec![2, 12, 99]] {
        let mut raw = cluster.backend.begin_sql(1).unwrap();
        raw.put(1, &value.key, &damaged).unwrap();
        raw.commit().unwrap();
        let result = query(&conn, "PRAGMA integrity_check");
        assert_eq!(result.len(), 1);
        assert!(
            result[0][0]
                .as_str()
                .unwrap()
                .starts_with("*** in database main ***\n"),
            "{result:?}"
        );
    }
    let mut raw = cluster.backend.begin_sql(1).unwrap();
    raw.put(1, &value.key, &value.value).unwrap();
    raw.commit().unwrap();
    assert_clean(&conn);
    assert_clean(&db.connect_readonly().unwrap());
}

fn private_writes_and_readonly(policy: JournalPolicy) {
    let db = Database::new(Arc::new(support::Cluster::new_sql()), 1, [7; 16]);
    db.initialize_with_policy(policy).unwrap();
    let conn = db.connect().unwrap();
    assert_clean(&conn);
    conn.execute("BEGIN; CREATE TABLE t(id INTEGER PRIMARY KEY, v TEXT NOT NULL, n INTEGER CHECK(n>=0)); CREATE INDEX tv ON t(v COLLATE NOCASE DESC); CREATE UNIQUE INDEX tn ON t(n) WHERE n>0; INSERT INTO t VALUES(1,'One',1),(2,'TWO',2),(3,'zero',0)").unwrap();
    assert_clean(&conn);
    conn.execute("SAVEPOINT s; ALTER TABLE t ADD COLUMN added TEXT DEFAULT 'new'; UPDATE t SET n=3 WHERE id=1; DELETE FROM t WHERE id=2; CREATE TABLE dropped(v); INSERT INTO dropped VALUES('x'); DROP TABLE dropped").unwrap();
    assert_clean(&conn);
    conn.execute("ROLLBACK TO s; RELEASE s; COMMIT; PRAGMA query_only=ON")
        .unwrap();
    assert_clean(&conn);
    assert_clean(&db.connect_readonly().unwrap());
    conn.execute("PRAGMA query_only=OFF; DELETE FROM t")
        .unwrap();
    assert_clean(&conn);
    conn.execute("DROP TABLE t").unwrap();
    assert_clean(&conn);
}

fn assert_clean(conn: &Connection) {
    for pragma in ["integrity_check", "quick_check"] {
        assert_eq!(
            query(conn, &format!("PRAGMA {pragma}")),
            vec![vec![json!("ok")]]
        );
    }
}

#[test]
fn sql_selected_integrity_private_rowid_schema() {
    selected_private_schema("");
}

#[test]
fn sql_selected_integrity_private_without_rowid_schema() {
    selected_private_schema(" WITHOUT ROWID");
}

fn selected_private_schema(suffix: &str) {
    let db = database();
    let conn = db.connect().unwrap();
    conn.execute(format!("CREATE TABLE t(id INTEGER PRIMARY KEY, v INTEGER CHECK(v>0)){suffix}; CREATE INDEX tv ON t(v); INSERT INTO t VALUES(1,10),(2,20); CREATE TABLE other(x); INSERT INTO other VALUES('untouched')")).unwrap();
    let old = db.connect_readonly().unwrap();
    old.execute("BEGIN; SELECT * FROM t").unwrap();
    conn.execute("BEGIN; UPDATE t SET v=11 WHERE id=1").unwrap();
    for pragma in ["integrity_check", "quick_check"] {
        assert_eq!(
            query(&conn, &format!("PRAGMA {pragma}('t')")),
            vec![vec![json!("ok")]]
        );
    }
    assert_eq!(
        query(&old, "SELECT v FROM t WHERE id=1"),
        vec![vec![json!(10)]]
    );
    conn.execute("SAVEPOINT s; ALTER TABLE t ADD COLUMN good INTEGER DEFAULT 7 CHECK(good>0)")
        .unwrap();
    assert_eq!(
        query(&conn, "PRAGMA quick_check('t')"),
        vec![vec![json!("ok")]]
    );
    assert_eq!(
        query(&conn, "SELECT sum(good) FROM t"),
        vec![vec![json!(14)]]
    );
    conn.execute("ROLLBACK TO s; RELEASE s; COMMIT").unwrap();
    old.execute("COMMIT").unwrap();
    assert_eq!(
        query(&old, "SELECT v FROM t WHERE id=1"),
        vec![vec![json!(11)]]
    );
    assert!(conn
        .execute("ALTER TABLE t ADD COLUMN bad INTEGER DEFAULT 0 CHECK(bad>0)")
        .is_err());
    let reopened = db.connect().unwrap();
    assert!(reopened.prepare("SELECT good FROM t").is_err());
    assert!(reopened.prepare("SELECT bad FROM t").is_err());
    assert_eq!(
        query(&reopened, "PRAGMA integrity_check('t')"),
        vec![vec![json!("ok")]]
    );
    assert_eq!(
        query(&reopened, "SELECT x FROM other"),
        vec![vec![json!("untouched")]]
    );
    assert_clean(&reopened);
}
