use super::*;

#[test]
fn sql_without_rowid_primary_keys_preserve_private_schema_and_certified_views() {
    let db = database();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE ids(id INTEGER PRIMARY KEY); INSERT INTO ids VALUES(41)")
        .unwrap();
    conn.execute("CREATE TABLE t(payload TEXT NOT NULL CHECK(length(payload)>0), a TEXT COLLATE NOCASE, b INTEGER, PRIMARY KEY(b DESC,a)) WITHOUT ROWID").unwrap();
    let old = db.connect_readonly().unwrap();
    old.execute("BEGIN").unwrap();
    assert_eq!(query(&old, "SELECT count(*) FROM t"), vec![vec![json!(0)]]);
    conn.execute(
        "BEGIN; INSERT INTO t VALUES('low','beta',1),('high','Alpha',2),('middle','zeta',2)",
    )
    .unwrap();
    assert_eq!(
        query(&conn, "SELECT last_insert_rowid()"),
        vec![vec![json!(41)]]
    );
    assert_eq!(
        query(&conn, "SELECT payload,a,b FROM t ORDER BY b DESC,a"),
        vec![
            vec![json!("high"), json!("Alpha"), json!(2)],
            vec![json!("middle"), json!("zeta"), json!(2)],
            vec![json!("low"), json!("beta"), json!(1)]
        ]
    );
    assert_eq!(
        conn.execute("INSERT INTO t VALUES('duplicate','ALPHA',2)")
            .unwrap_err()
            .sqlite_extended_result_code(),
        1555
    );
    assert_eq!(
        conn.execute("INSERT INTO t VALUES('missing',NULL,3)")
            .unwrap_err()
            .sqlite_extended_result_code(),
        1299
    );
    conn.execute("SAVEPOINT s; INSERT INTO t VALUES('discard','x',3); ALTER TABLE t ADD COLUMN discarded DEFAULT 9; ROLLBACK TO s; RELEASE s; ALTER TABLE t ADD COLUMN score INTEGER DEFAULT 7 CHECK(b>0)").unwrap();
    assert_clean(&conn);
    conn.execute("COMMIT").unwrap();
    assert_eq!(query(&old, "SELECT count(*) FROM t"), vec![vec![json!(0)]]);
    old.execute("COMMIT").unwrap();
    assert_eq!(
        query(&old, "SELECT payload,score FROM t ORDER BY b,a DESC"),
        vec![
            vec![json!("low"), json!(7)],
            vec![json!("middle"), json!(7)],
            vec![json!("high"), json!(7)]
        ]
    );
    assert_clean(&old);
    let reopened = db.connect().unwrap();
    assert_eq!(
        query(&reopened, "SELECT count(*),sum(score) FROM t"),
        vec![vec![json!(3), json!(21)]]
    );
    assert!(reopened.prepare("SELECT rowid FROM t").is_err());
    assert!(reopened.prepare("SELECT discarded FROM t").is_err());
    conn.execute("BEGIN; DROP TABLE t; ROLLBACK").unwrap();
    assert_eq!(query(&conn, "SELECT count(*) FROM t"), vec![vec![json!(3)]]);
}

#[test]
fn sql_without_rowid_long_primary_keys_split_and_scan_in_both_directions() {
    let db = database();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE t(k TEXT PRIMARY KEY, v INTEGER) WITHOUT ROWID; WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<70) INSERT INTO t SELECT printf('%05d',x)||hex(zeroblob(5000)),x FROM n").unwrap();
    assert_eq!(
        query(&conn, "SELECT count(*),sum(v),min(length(k)) FROM t"),
        vec![vec![json!(70), json!(2485), json!(10005)]]
    );
    assert_eq!(
        query(&conn, "SELECT v FROM t WHERE k>='00066' ORDER BY k"),
        (66..=70).map(|n| vec![json!(n)]).collect::<Vec<_>>()
    );
    assert_eq!(
        query(&conn, "SELECT v FROM t WHERE k<'00006' ORDER BY k DESC"),
        (1..=5).rev().map(|n| vec![json!(n)]).collect::<Vec<_>>()
    );
    conn.execute(
        "BEGIN; SAVEPOINT s; INSERT INTO t VALUES('discard',99); ROLLBACK TO s; RELEASE s; COMMIT",
    )
    .unwrap();
    assert_clean(&conn);
    drop(conn);
    let reopened = db.connect().unwrap();
    assert_eq!(
        query(&reopened, "SELECT count(*),sum(v) FROM t"),
        vec![vec![json!(70), json!(2485)]]
    );
    assert_clean(&reopened);
}

#[test]
fn sql_without_rowid_delete_keeps_trigger_images_and_retained_readers() {
    let db = database();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE t(payload TEXT, a TEXT, b INTEGER, PRIMARY KEY(b DESC,a)) WITHOUT ROWID; CREATE TABLE audit(b INTEGER,payload TEXT); INSERT INTO t VALUES('first','a',1),('second','b',2),('third','c',3),('last','d',4); CREATE TRIGGER mutate BEFORE DELETE ON t WHEN old.b=3 BEGIN DELETE FROM t WHERE b=2; INSERT INTO t VALUES('new','n',0); END; CREATE TRIGGER keep BEFORE DELETE ON t WHEN old.b=1 BEGIN SELECT RAISE(IGNORE); END; CREATE TRIGGER log AFTER DELETE ON t BEGIN INSERT INTO audit VALUES(old.b,old.payload); END").unwrap();
    let old = db.connect_readonly().unwrap();
    old.execute("BEGIN").unwrap();
    assert_eq!(query(&old, "SELECT count(*) FROM t"), vec![vec![json!(4)]]);
    conn.execute("BEGIN; SAVEPOINT s").unwrap();
    assert_eq!(
        query(
            &conn,
            "DELETE FROM t WHERE b!=4 RETURNING payload,b,(SELECT count(*) FROM t)"
        ),
        vec![vec![json!("third"), json!(3), json!(3)]]
    );
    assert_eq!(
        query(&conn, "SELECT b,payload FROM audit ORDER BY rowid"),
        vec![
            vec![json!(2), json!("second")],
            vec![json!(3), json!("third")]
        ]
    );
    assert_eq!(
        query(&conn, "SELECT b FROM t ORDER BY b"),
        vec![vec![json!(0)], vec![json!(1)], vec![json!(4)]]
    );
    conn.execute("ROLLBACK TO s; RELEASE s; DROP TRIGGER keep; CREATE TRIGGER stop BEFORE DELETE ON t WHEN old.b=1 BEGIN SELECT RAISE(ABORT,'stop'); END").unwrap();
    assert_eq!(
        conn.execute("DELETE FROM t WHERE b!=4")
            .unwrap_err()
            .sqlite_extended_result_code(),
        1811
    );
    assert_eq!(query(&conn, "SELECT count(*) FROM t"), vec![vec![json!(4)]]);
    assert_eq!(
        query(&conn, "SELECT count(*) FROM audit"),
        vec![vec![json!(0)]]
    );
    conn.execute("DROP TRIGGER stop; DELETE FROM t WHERE b!=4; COMMIT")
        .unwrap();
    assert_eq!(query(&old, "SELECT count(*) FROM t"), vec![vec![json!(4)]]);
    old.execute("COMMIT").unwrap();
    assert_eq!(
        query(&old, "SELECT b FROM t ORDER BY b"),
        vec![vec![json!(0)], vec![json!(4)]]
    );
    assert_clean(&old);
    let reopened = db.connect().unwrap();
    assert_eq!(
        query(&reopened, "SELECT b FROM audit ORDER BY rowid"),
        vec![vec![json!(2)], vec![json!(3)], vec![json!(1)]]
    );
    assert_clean(&reopened);
}

#[test]
fn sql_without_rowid_delete_long_keys_rebalances_and_rolls_back() {
    let db = database();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE t(payload BLOB, k TEXT COLLATE BINARY, n INTEGER, PRIMARY KEY(n DESC,k COLLATE NOCASE)) WITHOUT ROWID; WITH RECURSIVE s(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM s WHERE x<70) INSERT INTO t SELECT zeroblob(123),printf('%05d',x)||hex(zeroblob(5000)),x FROM s").unwrap();
    let old = db.connect_readonly().unwrap();
    old.execute("BEGIN").unwrap();
    assert_eq!(
        query(&old, "SELECT count(*),sum(n) FROM t"),
        vec![vec![json!(70), json!(2485)]]
    );
    conn.execute("BEGIN; SAVEPOINT s; DELETE FROM t WHERE n%2=0")
        .unwrap();
    assert_eq!(
        query(&conn, "SELECT count(*),sum(n) FROM t"),
        vec![vec![json!(35), json!(1225)]]
    );
    assert_clean(&conn);
    conn.execute("ROLLBACK TO s; RELEASE s; DELETE FROM t WHERE n>3 AND n<68; COMMIT")
        .unwrap();
    assert_eq!(
        query(&old, "SELECT count(*),sum(n) FROM t"),
        vec![vec![json!(70), json!(2485)]]
    );
    assert_eq!(
        query(&conn, "SELECT n FROM t ORDER BY n"),
        [1, 2, 3, 68, 69, 70]
            .into_iter()
            .map(|n| vec![json!(n)])
            .collect::<Vec<_>>()
    );
    assert_eq!(
        query(&conn, "SELECT n FROM t ORDER BY n DESC"),
        [70, 69, 68, 3, 2, 1]
            .into_iter()
            .map(|n| vec![json!(n)])
            .collect::<Vec<_>>()
    );
    assert_clean(&conn);
    old.execute("COMMIT").unwrap();
    let reopened = db.connect().unwrap();
    reopened.execute("DELETE FROM t; DELETE FROM t").unwrap();
    assert_eq!(
        query(&reopened, "SELECT changes(),count(*) FROM t"),
        vec![vec![json!(0), json!(0)]]
    );
    assert_clean(&reopened);
}

fn assert_clean(conn: &Connection) {
    for pragma in ["integrity_check", "quick_check"] {
        assert_eq!(
            query(conn, &format!("PRAGMA {pragma}")),
            vec![vec![json!("ok")]]
        );
    }
}
