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

#[test]
fn sql_without_rowid_update_keeps_retained_readers_and_statement_undo() {
    let db = database();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE ids(id INTEGER PRIMARY KEY); INSERT INTO ids VALUES(41); CREATE TABLE t(payload TEXT, a TEXT COLLATE BINARY, b INTEGER, PRIMARY KEY(b DESC,a COLLATE NOCASE)) WITHOUT ROWID; CREATE TABLE audit(old_b INTEGER,new_b INTEGER,payload TEXT); INSERT INTO t VALUES('first','a',1),('second','b',2),('third','c',3); CREATE TRIGGER log AFTER UPDATE ON t BEGIN INSERT INTO audit VALUES(old.b,new.b,new.payload); END").unwrap();
    let old = db.connect_readonly().unwrap();
    old.execute("BEGIN").unwrap();
    assert_eq!(query(&old, "SELECT sum(b) FROM t"), vec![vec![json!(6)]]);
    conn.execute("BEGIN; SAVEPOINT s; UPDATE t SET b=b+10,payload=123")
        .unwrap();
    assert_eq!(
        query(
            &conn,
            "SELECT changes(),last_insert_rowid(),sum(b),min(typeof(payload)) FROM t"
        ),
        vec![vec![json!(3), json!(41), json!(36), json!("text")]]
    );
    assert_eq!(
        query(
            &conn,
            "SELECT old_b,new_b,payload FROM audit ORDER BY old_b"
        ),
        (1..=3)
            .map(|n| vec![json!(n), json!(n + 10), json!("123")])
            .collect::<Vec<_>>()
    );
    conn.execute("ROLLBACK TO s; RELEASE s").unwrap();
    assert_eq!(
        query(&conn, "SELECT count(*) FROM audit"),
        vec![vec![json!(0)]]
    );
    assert_eq!(
        conn.execute("UPDATE t SET a='same',b=9")
            .unwrap_err()
            .sqlite_extended_result_code(),
        1555
    );
    assert_eq!(query(&conn, "SELECT sum(b) FROM t"), vec![vec![json!(6)]]);
    assert_eq!(
        query(&conn, "SELECT count(*) FROM audit"),
        vec![vec![json!(0)]]
    );
    assert_eq!(
        query(
            &conn,
            "UPDATE t SET a=upper(a),payload=456 WHERE b=2 RETURNING a,b,payload,typeof(payload)"
        ),
        vec![vec![json!("B"), json!(2), json!("456"), json!("text")]]
    );
    conn.execute("COMMIT").unwrap();
    assert_eq!(
        query(&old, "SELECT a,payload FROM t WHERE b=2"),
        vec![vec![json!("b"), json!("second")]]
    );
    old.execute("COMMIT").unwrap();
    assert_eq!(
        query(&old, "SELECT a,payload FROM t WHERE b=2"),
        vec![vec![json!("B"), json!("456")]]
    );
    assert_clean(&old);
    let reopened = db.connect().unwrap();
    assert_eq!(
        query(&reopened, "SELECT old_b,new_b,payload FROM audit"),
        vec![vec![json!(2), json!(2), json!("456")]]
    );
    reopened.execute("CREATE TABLE names(rowid TEXT,_rowid_ TEXT,oid TEXT,k INTEGER PRIMARY KEY) WITHOUT ROWID; CREATE TABLE names_audit(v TEXT); INSERT INTO names VALUES('r','u','o',1); CREATE TRIGGER names_log BEFORE UPDATE ON names WHEN old.rowid='r' AND new.oid='O' BEGIN INSERT INTO names_audit VALUES(old.rowid||old._rowid_||old.oid||new.rowid||new._rowid_||new.oid); END").unwrap();
    assert_eq!(
        query(&reopened, "UPDATE names SET rowid=upper(rowid),_rowid_=upper(_rowid_),oid=upper(oid),k=2 RETURNING rowid,_rowid_,oid,k,(SELECT count(*) FROM names AS n WHERE n.k<=names.k)"),
        vec![vec![json!("R"),json!("U"),json!("O"),json!(2),json!(1)]]
    );
    assert_eq!(
        query(&reopened, "SELECT v FROM names_audit"),
        vec![vec![json!("ruoRUO")]]
    );
    assert_clean(&reopened);
}

#[test]
fn sql_without_rowid_update_long_keys_rebalance_and_rollback() {
    let db = database();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE t(payload BLOB,k TEXT COLLATE NOCASE,n INTEGER,PRIMARY KEY(k,n DESC)) WITHOUT ROWID; WITH RECURSIVE s(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM s WHERE x<70) INSERT INTO t SELECT zeroblob(123),printf('%05d',x)||hex(zeroblob(5000)),x FROM s").unwrap();
    let old = db.connect_readonly().unwrap();
    old.execute("BEGIN").unwrap();
    assert_eq!(
        query(&old, "SELECT count(*),sum(n) FROM t"),
        vec![vec![json!(70), json!(2485)]]
    );
    conn.execute("BEGIN; SAVEPOINT s; UPDATE t SET k=printf('%05d',n+100)||hex(zeroblob(5000)),n=n+100,payload=zeroblob(333)").unwrap();
    assert_eq!(
        query(
            &conn,
            "SELECT changes(),count(*),sum(n),min(length(k)),min(length(payload)) FROM t"
        ),
        vec![vec![
            json!(70),
            json!(70),
            json!(9485),
            json!(10005),
            json!(333)
        ]]
    );
    assert_clean(&conn);
    conn.execute("ROLLBACK TO s; RELEASE s; UPDATE t SET k=printf('%05d',n+100)||hex(zeroblob(5000)),n=n+100,payload=zeroblob(333) WHERE n%2=0; COMMIT").unwrap();
    assert_eq!(
        query(&old, "SELECT count(*),sum(n),max(length(payload)) FROM t"),
        vec![vec![json!(70), json!(2485), json!(123)]]
    );
    let mut expected = (1..=70)
        .map(|n| if n % 2 == 0 { n + 100 } else { n })
        .collect::<Vec<_>>();
    expected.sort();
    assert_eq!(
        query(&conn, "SELECT n FROM t ORDER BY k,n DESC"),
        expected.iter().map(|n| vec![json!(n)]).collect::<Vec<_>>()
    );
    assert_eq!(
        query(&conn, "SELECT n FROM t ORDER BY k DESC,n"),
        expected
            .iter()
            .rev()
            .map(|n| vec![json!(n)])
            .collect::<Vec<_>>()
    );
    assert_clean(&conn);
    old.execute("COMMIT").unwrap();
    let reopened = db.connect().unwrap();
    assert_eq!(
        query(&reopened, "SELECT count(*),sum(n) FROM t"),
        vec![vec![json!(70), json!(5985)]]
    );
    assert_clean(&reopened);
}

#[test]
fn sql_update_from_left_join_seeks_clear_the_previous_unmatched_row() {
    let db = database();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE target(id INTEGER PRIMARY KEY,val INTEGER); CREATE TABLE a(id INTEGER PRIMARY KEY,k INTEGER); CREATE TABLE b(k INTEGER PRIMARY KEY,bump INTEGER); INSERT INTO target VALUES(1,10),(2,20),(3,30); INSERT INTO a VALUES(1,100),(2,200),(3,300); INSERT INTO b VALUES(100,7),(300,9)").unwrap();
    let expected = vec![
        vec![json!(1), json!(7)],
        vec![json!(2), json!(-1)],
        vec![json!(3), json!(9)],
    ];
    assert_eq!(
        query(
            &conn,
            "SELECT a.id,coalesce(b.bump,-1) FROM a LEFT JOIN b ON a.k=b.k ORDER BY a.id"
        ),
        expected
    );
    conn.execute("BEGIN; SAVEPOINT s; UPDATE target SET val=coalesce(b.bump,-1) FROM a LEFT JOIN b ON a.k=b.k WHERE target.id=a.id").unwrap();
    assert_eq!(
        query(&conn, "SELECT id,val FROM target ORDER BY id"),
        expected
    );
    conn.execute("ROLLBACK TO s; RELEASE s; CREATE INDEX by_k ON b(k)")
        .unwrap();
    assert_eq!(query(&conn,"SELECT a.id,coalesce(b.bump,-1) FROM a LEFT JOIN b INDEXED BY by_k ON a.k=b.k ORDER BY a.id"),expected);
    assert_eq!(query(&conn,"SELECT a.id,coalesce(b.bump,-1) FROM a LEFT JOIN b NOT INDEXED ON a.k=b.k AND a.id<>2 ORDER BY a.id"),expected);
    conn.execute("UPDATE target SET val=coalesce(b.bump,-1) FROM a LEFT JOIN b INDEXED BY by_k ON a.k=b.k WHERE target.id=a.id; COMMIT").unwrap();
    assert_eq!(
        query(&conn, "SELECT id,val FROM target ORDER BY id"),
        expected
    );
    assert_clean(&conn);
}

#[test]
fn sql_without_rowid_secondary_indexes_keep_snapshots_schema_and_constraint_undo() {
    let db = database();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE t(gone TEXT,payload TEXT UNIQUE,a TEXT,b INTEGER,PRIMARY KEY(b DESC,a COLLATE NOCASE)) WITHOUT ROWID; CREATE INDEX by_a ON t(a COLLATE BINARY); INSERT INTO t VALUES('drop','one','Alpha',1),('drop','two','beta',2),('drop','three','gamma',3)").unwrap();
    let reader = db.connect_readonly().unwrap();
    reader.execute("BEGIN").unwrap();
    assert_eq!(
        query(
            &reader,
            "SELECT payload,b FROM t INDEXED BY by_a WHERE a='Alpha'"
        ),
        vec![vec![json!("one"), json!(1)]]
    );
    conn.execute("BEGIN; SAVEPOINT s; UPDATE t SET b=b+10,payload=upper(payload); DELETE FROM t WHERE payload='TWO'").unwrap();
    assert_eq!(
        query(
            &conn,
            "SELECT a,b,payload FROM t INDEXED BY by_a ORDER BY b"
        ),
        vec![
            vec![json!("Alpha"), json!(11), json!("ONE")],
            vec![json!("gamma"), json!(13), json!("THREE")]
        ]
    );
    assert_clean(&conn);
    conn.execute("ROLLBACK TO s; RELEASE s").unwrap();
    assert_eq!(
        conn.execute("UPDATE t SET payload='same'")
            .unwrap_err()
            .sqlite_extended_result_code(),
        2067
    );
    assert_eq!(
        query(&conn, "SELECT payload FROM t ORDER BY b"),
        vec![vec![json!("one")], vec![json!("two")], vec![json!("three")]]
    );
    conn.execute("ALTER TABLE t DROP COLUMN gone; ALTER TABLE t RENAME COLUMN a TO label; UPDATE t SET label='ALPHA',b=11,payload='new' WHERE b=1; COMMIT").unwrap();
    assert_eq!(
        query(
            &reader,
            "SELECT gone,payload,b FROM t INDEXED BY by_a WHERE a='Alpha'"
        ),
        vec![vec![json!("drop"), json!("one"), json!(1)]]
    );
    reader.execute("COMMIT").unwrap();
    let reopened = db.connect().unwrap();
    assert_eq!(
        query(
            &reopened,
            "SELECT label,b,payload FROM t INDEXED BY by_a WHERE label='ALPHA'"
        ),
        vec![vec![json!("ALPHA"), json!(11), json!("new")]]
    );
    assert_eq!(
        query(&reopened, "PRAGMA index_xinfo(by_a)"),
        vec![
            vec![
                json!(0),
                json!(1),
                json!("label"),
                json!(0),
                json!("BINARY"),
                json!(1)
            ],
            vec![
                json!(1),
                json!(2),
                json!("b"),
                json!(1),
                json!("BINARY"),
                json!(0)
            ],
            vec![
                json!(2),
                json!(1),
                json!("label"),
                json!(0),
                json!("NOCASE"),
                json!(0)
            ]
        ]
    );
    reopened
        .execute("REINDEX; DELETE FROM t WHERE b=2")
        .unwrap();
    assert_clean(&reopened);
}

#[test]
fn sql_without_rowid_secondary_long_keys_split_update_delete_and_reopen() {
    let db = database();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE t(payload TEXT,k TEXT,n INTEGER,PRIMARY KEY(n DESC,k)) WITHOUT ROWID; CREATE INDEX by_payload ON t(payload); CREATE UNIQUE INDEX by_k ON t(k); WITH RECURSIVE numbers(x) AS(VALUES(1) UNION ALL SELECT x+1 FROM numbers WHERE x<70) INSERT INTO t SELECT printf('%02d',x%7),printf('%05d',x)||hex(zeroblob(5000)),x FROM numbers").unwrap();
    assert_eq!(
        query(
            &conn,
            "SELECT count(*),sum(n),min(length(k)) FROM t INDEXED BY by_payload"
        ),
        vec![vec![json!(70), json!(2485), json!(10005)]]
    );
    let old = db.connect_readonly().unwrap();
    old.execute("BEGIN").unwrap();
    assert_eq!(
        query(
            &old,
            "SELECT sum(n) FROM t INDEXED BY by_payload WHERE payload='00'"
        ),
        vec![vec![json!(385)]]
    );
    conn.execute("BEGIN; SAVEPOINT s; UPDATE t SET k=k||'!',n=n+100,payload='changed' WHERE n%7=0; DELETE FROM t WHERE n%7=1").unwrap();
    assert_eq!(query(&conn,"SELECT count(*),sum(n),min(length(k)) FROM t INDEXED BY by_payload WHERE payload='changed'"),vec![vec![json!(10),json!(1385),json!(10006)]]);
    assert_clean(&conn);
    conn.execute("ROLLBACK TO s; RELEASE s; UPDATE t SET k=k||'!',n=n+100,payload='changed' WHERE n%7=0; COMMIT").unwrap();
    assert_eq!(
        query(
            &old,
            "SELECT sum(n) FROM t INDEXED BY by_payload WHERE payload='00'"
        ),
        vec![vec![json!(385)]]
    );
    old.execute("COMMIT").unwrap();
    drop(conn);
    let reopened = db.connect().unwrap();
    assert_eq!(
        query(&reopened, "SELECT count(*),sum(n) FROM t INDEXED BY by_k"),
        vec![vec![json!(70), json!(3485)]]
    );
    reopened
        .execute("REINDEX by_k; DELETE FROM t WHERE payload='changed'")
        .unwrap();
    assert_eq!(
        query(
            &reopened,
            "SELECT count(*),sum(n) FROM t INDEXED BY by_payload"
        ),
        vec![vec![json!(60), json!(2100)]]
    );
    assert_clean(&reopened);
}

#[test]
fn sql_secondary_constraint_order_survives_schema_reload() {
    let db = database();
    for (i, suffix) in ["", " WITHOUT ROWID"].into_iter().enumerate() {
        let name = format!("t{i}");
        let conn = db.connect().unwrap();
        conn.execute(format!("CREATE TABLE {name}(k TEXT PRIMARY KEY ON CONFLICT IGNORE,v TEXT UNIQUE ON CONFLICT IGNORE,w TEXT){suffix}; CREATE UNIQUE INDEX unique_w_{i} ON {name}(w); INSERT INTO {name} VALUES('a','one','first'),('b','two','second')")).unwrap();
        let indexes = query(&conn, &format!("PRAGMA index_list({name})"));
        let reopened = db.connect().unwrap();
        assert_eq!(
            reopened
                .execute(format!("INSERT INTO {name} VALUES('new','one','second')"))
                .unwrap_err()
                .sqlite_extended_result_code(),
            2067
        );
        assert_eq!(
            query(&reopened, &format!("PRAGMA index_list({name})")),
            indexes
        );
        assert_eq!(
            query(
                &reopened,
                &format!("SELECT k FROM {name} INDEXED BY unique_w_{i} WHERE w='second'")
            ),
            vec![vec![json!("b")]]
        );
        assert_eq!(
            query(&reopened, &format!("SELECT count(*) FROM {name}")),
            vec![vec![json!(2)]]
        );
        assert_clean(&reopened);
    }
}

#[test]
fn sql_without_rowid_upsert_keeps_retained_readers_and_savepoint_undo() {
    let db = database();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE t(v INTEGER UNIQUE,a TEXT,b INTEGER,PRIMARY KEY(b DESC,a COLLATE NOCASE)) WITHOUT ROWID; CREATE INDEX by_a ON t(a COLLATE BINARY); INSERT INTO t VALUES(7,'001',1),(8,'002',2)").unwrap();
    let reader = db.connect_readonly().unwrap();
    reader.execute("BEGIN").unwrap();
    let original = query(&reader, "SELECT a,b,v FROM t INDEXED BY by_a ORDER BY a");
    conn.execute("BEGIN; SAVEPOINT s; INSERT INTO t VALUES(7,'003',3) ON CONFLICT(v) DO UPDATE SET a=excluded.a,b=excluded.b").unwrap();
    assert_eq!(
        query(&conn, "SELECT a,b FROM t WHERE v=7"),
        vec![vec![json!("003"), json!(3)]]
    );
    assert_clean(&conn);
    conn.execute("ROLLBACK TO s; RELEASE s").unwrap();
    assert_eq!(
        query(&conn, "SELECT a,b,v FROM t INDEXED BY by_a ORDER BY a"),
        original
    );
    conn.execute("INSERT INTO t VALUES(7,'004',4) ON CONFLICT(v) DO UPDATE SET a=excluded.a,b=excluded.b; COMMIT").unwrap();
    assert_eq!(
        query(&reader, "SELECT a,b,v FROM t INDEXED BY by_a ORDER BY a"),
        original
    );
    reader.execute("COMMIT").unwrap();
    let reopened = db.connect().unwrap();
    assert_eq!(
        query(
            &reopened,
            "SELECT a,b,v FROM t INDEXED BY by_a WHERE a='004'"
        ),
        vec![vec![json!("004"), json!(4), json!(7)]]
    );
    assert_clean(&reopened);
}

#[test]
fn sql_without_rowid_upsert_failure_preserves_earlier_statements() {
    let db = database();
    let conn = db.connect().unwrap();
    for mode in ["ABORT", "FAIL", "IGNORE", "ROLLBACK"] {
        for (set, code) in [("k='b'", 1555), ("v='two'", 2067)] {
            conn.execute("CREATE TABLE t(k TEXT PRIMARY KEY ON CONFLICT IGNORE,v TEXT UNIQUE ON CONFLICT FAIL) WITHOUT ROWID; INSERT INTO t VALUES('a','one'),('b','two'); BEGIN; INSERT INTO t VALUES('pending','kept')").unwrap();
            let error = conn.execute(format!("INSERT OR {mode} INTO t VALUES('fresh','added'),('a','conflict') ON CONFLICT(k) DO UPDATE SET {set}")).unwrap_err();
            assert_eq!(
                error.sqlite_extended_result_code(),
                code,
                "{mode} {set}: {error:?}"
            );
            assert_eq!(
                query(&conn, "SELECT k,v FROM t ORDER BY k"),
                vec![
                    vec![json!("a"), json!("one")],
                    vec![json!("b"), json!("two")],
                    vec![json!("pending"), json!("kept")]
                ]
            );
            conn.execute("COMMIT").unwrap();
            assert_clean(&conn);
            conn.execute("DROP TABLE t").unwrap();
        }
    }
}

#[test]
fn sql_without_rowid_upsert_long_keys_rebalance_and_reopen() {
    let db = database();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE t(v INTEGER UNIQUE,k TEXT,n INTEGER,PRIMARY KEY(n DESC,k)) WITHOUT ROWID; CREATE INDEX by_k ON t(k); WITH RECURSIVE numbers(x) AS(VALUES(1) UNION ALL SELECT x+1 FROM numbers WHERE x<70) INSERT INTO t SELECT x,printf('%05d',x)||hex(zeroblob(5000)),x FROM numbers").unwrap();
    conn.execute("BEGIN; SAVEPOINT s; INSERT INTO t SELECT v,k||'!',n+100 FROM t WHERE true ON CONFLICT(v) DO UPDATE SET k=excluded.k,n=excluded.n").unwrap();
    assert_eq!(
        query(
            &conn,
            "SELECT count(*),sum(n),min(length(k)) FROM t INDEXED BY by_k"
        ),
        vec![vec![json!(70), json!(9485), json!(10006)]]
    );
    assert_clean(&conn);
    conn.execute("ROLLBACK TO s; RELEASE s").unwrap();
    assert_eq!(
        query(&conn, "SELECT count(*),sum(n),min(length(k)) FROM t"),
        vec![vec![json!(70), json!(2485), json!(10005)]]
    );
    conn.execute("INSERT INTO t SELECT v,k||'!',n+100 FROM t WHERE true ON CONFLICT(v) DO UPDATE SET k=excluded.k,n=excluded.n; COMMIT").unwrap();
    drop(conn);
    let reopened = db.connect().unwrap();
    assert_eq!(
        query(
            &reopened,
            "SELECT v,n FROM t INDEXED BY by_k WHERE k>='00069' ORDER BY k"
        ),
        vec![vec![json!(69), json!(169)], vec![json!(70), json!(170)]]
    );
    assert_clean(&reopened);
}

#[test]
fn sql_without_rowid_replace_keeps_readers_savepoints_and_all_indexes() {
    let db = database();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE t(v TEXT UNIQUE,a TEXT,b INTEGER,PRIMARY KEY(b DESC,a COLLATE NOCASE)) WITHOUT ROWID; CREATE INDEX by_a ON t(a COLLATE BINARY); CREATE INDEX expression_idx ON t(length(v)) WHERE b>0; INSERT INTO t VALUES('one','Alpha',1),('two','Beta',2),('three','Gamma',3)").unwrap();
    let reader = db.connect_readonly().unwrap();
    reader.execute("BEGIN").unwrap();
    let original = query(&reader, "SELECT a,b,v FROM t INDEXED BY by_a ORDER BY a");
    conn.execute("BEGIN; SAVEPOINT s; REPLACE INTO t VALUES('two','Alpha',1)")
        .unwrap();
    assert_eq!(query(&conn, "SELECT count(*) FROM t"), vec![vec![json!(2)]]);
    assert_clean(&conn);
    conn.execute("ROLLBACK TO s; RELEASE s").unwrap();
    assert_eq!(
        query(&conn, "SELECT a,b,v FROM t INDEXED BY by_a ORDER BY a"),
        original
    );
    conn.execute("UPDATE OR REPLACE t SET a='Beta',b=2 WHERE a='Alpha'; COMMIT")
        .unwrap();
    assert_eq!(
        query(&reader, "SELECT a,b,v FROM t INDEXED BY by_a ORDER BY a"),
        original
    );
    reader.execute("COMMIT").unwrap();
    let reopened = db.connect().unwrap();
    assert_eq!(
        query(&reopened, "SELECT a,b,v FROM t INDEXED BY by_a ORDER BY a"),
        vec![
            vec![json!("Beta"), json!(2), json!("one")],
            vec![json!("Gamma"), json!(3), json!("three")]
        ]
    );
    assert_clean(&reopened);
}

#[test]
fn sql_without_rowid_replace_later_failure_restores_conflicts() {
    let db = database();
    let conn = db.connect().unwrap();
    for operation in [
        "INSERT OR REPLACE INTO t VALUES('a','two',1),('fresh','three',-1)",
        "UPDATE OR REPLACE t SET k=CASE k WHEN 'a' THEN 'b' ELSE k END,checked=CASE k WHEN 'c' THEN -1 ELSE 1 END",
    ] {
        conn.execute("CREATE TABLE t(k TEXT PRIMARY KEY,v TEXT UNIQUE,checked INTEGER CHECK(checked>0)) WITHOUT ROWID; CREATE INDEX by_v ON t(length(v)); INSERT INTO t VALUES('a','one',1),('b','two',1),('c','three',1); BEGIN; INSERT INTO t VALUES('pending','kept',1)").unwrap();
        let original=query(&conn,"SELECT * FROM t ORDER BY k");
        let error=conn.execute(operation).unwrap_err();
        assert_eq!(error.sqlite_extended_result_code(),275,"{operation}: {error:?}");
        assert_eq!(query(&conn,"SELECT * FROM t ORDER BY k"),original);
        conn.execute("COMMIT").unwrap();
        let reopened=db.connect().unwrap();
        assert_eq!(query(&reopened,"SELECT count(*) FROM t"),vec![vec![json!(4)]]);
        assert_clean(&reopened);
        conn.execute("DROP TABLE t").unwrap();
    }
}

#[test]
fn sql_without_rowid_replace_long_keys_rebalance_and_reopen() {
    let db = database();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE t(v INTEGER UNIQUE,k TEXT,n INTEGER,PRIMARY KEY(n DESC,k)) WITHOUT ROWID; CREATE INDEX by_k ON t(k); WITH RECURSIVE numbers(x) AS(VALUES(1) UNION ALL SELECT x+1 FROM numbers WHERE x<70) INSERT INTO t SELECT x,printf('%05d',x)||hex(zeroblob(5000)),x FROM numbers").unwrap();
    conn.execute("BEGIN; SAVEPOINT s; REPLACE INTO t SELECT v,k||'!',n+100 FROM t")
        .unwrap();
    assert_eq!(
        query(
            &conn,
            "SELECT count(*),sum(n),min(length(k)) FROM t INDEXED BY by_k"
        ),
        vec![vec![json!(70), json!(9485), json!(10006)]]
    );
    conn.execute("UPDATE OR REPLACE t SET k=(SELECT k FROM t WHERE v=2),n=(SELECT n FROM t WHERE v=2) WHERE v=1").unwrap();
    assert_eq!(
        query(
            &conn,
            "SELECT count(*),sum(n),sum(v) FROM t INDEXED BY by_k"
        ),
        vec![vec![json!(69), json!(9384), json!(2483)]]
    );
    assert_clean(&conn);
    conn.execute("ROLLBACK TO s; RELEASE s").unwrap();
    assert_eq!(
        query(&conn, "SELECT count(*),sum(n),min(length(k)) FROM t"),
        vec![vec![json!(70), json!(2485), json!(10005)]]
    );
    conn.execute("REPLACE INTO t SELECT v,k||'!',n+100 FROM t; COMMIT")
        .unwrap();
    drop(conn);
    let reopened = db.connect().unwrap();
    assert_eq!(
        query(
            &reopened,
            "SELECT v,n FROM t INDEXED BY by_k WHERE k>='00069' ORDER BY k"
        ),
        vec![vec![json!(69), json!(169)], vec![json!(70), json!(170)]]
    );
    assert_clean(&reopened);
}

#[test]
fn sql_without_rowid_foreign_keys_preserve_readers_savepoints_and_indexes() {
    let db = database();
    let conn = db.connect().unwrap();
    conn.execute("PRAGMA foreign_keys=ON; CREATE TABLE p(a TEXT COLLATE NOCASE,b INTEGER,PRIMARY KEY(b DESC,a)) WITHOUT ROWID; CREATE TABLE c(k TEXT PRIMARY KEY,x TEXT,y INTEGER,FOREIGN KEY(x,y) REFERENCES p(a,b) ON UPDATE CASCADE ON DELETE CASCADE) WITHOUT ROWID; CREATE INDEX by_parent ON c(y,x COLLATE NOCASE); INSERT INTO p VALUES('One',1),('Two',2); INSERT INTO c VALUES('first','One',1),('second','Two',2)").unwrap();
    let read =
        |c: &mako_sql::Connection| query(c, "SELECT k,x,y FROM c INDEXED BY by_parent ORDER BY k");
    let original = read(&conn);
    let reader = db.connect().unwrap();
    reader.execute("BEGIN").unwrap();
    assert_eq!(read(&reader), original);
    conn.execute("BEGIN; SAVEPOINT s; UPDATE p SET a='Moved',b=3 WHERE b=1")
        .unwrap();
    assert_eq!(
        read(&conn)[0],
        vec![json!("first"), json!("Moved"), json!(3)]
    );
    conn.execute("ROLLBACK TO s; RELEASE s").unwrap();
    assert_eq!(read(&conn), original);
    conn.execute("UPDATE p SET a='Moved',b=3 WHERE b=1; COMMIT")
        .unwrap();
    assert_eq!(read(&reader), original);
    reader.execute("COMMIT").unwrap();
    let reopened = db.connect().unwrap();
    assert_eq!(
        read(&reopened)[0],
        vec![json!("first"), json!("Moved"), json!(3)]
    );
    assert!(query(&reopened, "PRAGMA foreign_key_check").is_empty());
    assert_eq!(
        query(&reopened, "PRAGMA integrity_check"),
        vec![vec![json!("ok")]]
    );
}

#[test]
fn sql_without_rowid_foreign_key_cascades_undo_after_later_constraint_failure() {
    let db = database();
    let conn = db.connect().unwrap();
    conn.execute("PRAGMA foreign_keys=ON; CREATE TABLE p(k TEXT PRIMARY KEY CHECK(k<>'bad')) WITHOUT ROWID; CREATE TABLE c(k TEXT PRIMARY KEY,pid TEXT REFERENCES p ON UPDATE CASCADE) WITHOUT ROWID; CREATE INDEX by_parent ON c(pid); INSERT INTO p VALUES('a'),('b'); INSERT INTO c VALUES('ca','a'),('cb','b'); BEGIN; INSERT INTO p VALUES('pending')").unwrap();
    let original = query(&conn, "SELECT * FROM c INDEXED BY by_parent ORDER BY k");
    let error = conn
        .execute("UPDATE p SET k=CASE k WHEN 'a' THEN 'moved' WHEN 'b' THEN 'bad' ELSE k END")
        .unwrap_err();
    assert_eq!(error.sqlite_extended_result_code(), 275, "{error:?}");
    assert_eq!(
        query(&conn, "SELECT * FROM c INDEXED BY by_parent ORDER BY k"),
        original
    );
    assert_eq!(
        query(&conn, "SELECT k FROM p ORDER BY k"),
        vec![vec![json!("a")], vec![json!("b")], vec![json!("pending")]]
    );
    conn.execute("COMMIT").unwrap();
    let reopened = db.connect().unwrap();
    assert!(query(&reopened, "PRAGMA foreign_key_check").is_empty());
    assert_eq!(
        query(&reopened, "PRAGMA integrity_check"),
        vec![vec![json!("ok")]]
    );
}

#[test]
fn sql_without_rowid_deferred_foreign_key_failure_can_be_repaired() {
    let db = database();
    let conn = db.connect().unwrap();
    conn.execute("PRAGMA foreign_keys=ON; CREATE TABLE p(a TEXT,b INTEGER,PRIMARY KEY(b DESC,a)) WITHOUT ROWID; CREATE TABLE c(k TEXT PRIMARY KEY,x TEXT,y INTEGER,FOREIGN KEY(x,y) REFERENCES p(a,b) DEFERRABLE INITIALLY DEFERRED) WITHOUT ROWID; SAVEPOINT outer_tx; INSERT INTO c VALUES('first','one',1)").unwrap();
    let error = conn.execute("RELEASE outer_tx").unwrap_err();
    assert!(error.to_string().contains("FOREIGN KEY"), "{error:?}");

    conn.execute("SAVEPOINT inner_tx; INSERT INTO c VALUES('discarded','missing',2); ROLLBACK TO inner_tx; RELEASE inner_tx; INSERT INTO p VALUES('one',1); RELEASE outer_tx").unwrap();

    conn.execute("BEGIN; DELETE FROM p").unwrap();
    let error = conn.execute("COMMIT").unwrap_err();
    assert!(error.to_string().contains("FOREIGN KEY"), "{error:?}");
    conn.execute("DELETE FROM c; COMMIT").unwrap();
    let reopened = db.connect().unwrap();
    assert_eq!(
        query(&reopened, "SELECT count(*) FROM c"),
        vec![vec![json!(0)]]
    );
    assert!(query(&reopened, "PRAGMA foreign_key_check").is_empty());
}

#[test]
fn sql_without_rowid_foreign_key_replace_recheck_restores_trigger_effects() {
    for operation in [
        "REPLACE INTO p VALUES('b','new')",
        "UPDATE OR REPLACE p SET k='b' WHERE k='a'",
        "UPDATE p SET k='b' WHERE k='a'",
    ] {
        let db = database();
        let conn = db.connect().unwrap();
        conn.execute("PRAGMA foreign_keys=ON; CREATE TABLE p(k TEXT PRIMARY KEY ON CONFLICT REPLACE,v TEXT) WITHOUT ROWID; CREATE TABLE c(k TEXT PRIMARY KEY,pid TEXT REFERENCES p ON DELETE CASCADE) WITHOUT ROWID; CREATE INDEX by_parent ON c(pid); CREATE TRIGGER recreate AFTER DELETE ON c BEGIN INSERT INTO p VALUES('b','trigger'); END; INSERT INTO p VALUES('a','one'),('b','two'); INSERT INTO c VALUES('child','b'); BEGIN; INSERT INTO p VALUES('pending','kept')").unwrap();
        let parents = query(&conn, "SELECT * FROM p ORDER BY k");
        let children = query(&conn, "SELECT * FROM c INDEXED BY by_parent");
        let error = conn.execute(operation).unwrap_err();
        assert_eq!(
            error.sqlite_extended_result_code(),
            1555,
            "{operation}: {error:?}"
        );
        assert_eq!(query(&conn, "SELECT * FROM p ORDER BY k"), parents);
        assert_eq!(
            query(&conn, "SELECT * FROM c INDEXED BY by_parent"),
            children
        );
        conn.execute("COMMIT").unwrap();
        let reopened = db.connect().unwrap();
        assert_eq!(query(&reopened, "SELECT * FROM p ORDER BY k"), parents);
        assert_eq!(
            query(&reopened, "PRAGMA integrity_check"),
            vec![vec![json!("ok")]]
        );
    }
}

#[test]
fn sql_without_rowid_foreign_key_drop_rollback_restores_catalog_and_children() {
    let db = database();
    let conn = db.connect().unwrap();
    conn.execute("PRAGMA foreign_keys=ON; CREATE TABLE p(k TEXT PRIMARY KEY DESC) WITHOUT ROWID; CREATE TABLE c(k TEXT PRIMARY KEY,pid TEXT REFERENCES p ON DELETE CASCADE) WITHOUT ROWID; CREATE INDEX by_parent ON c(pid); INSERT INTO p VALUES('a'),('z'); INSERT INTO c VALUES('ca','a'),('cz','z')").unwrap();
    let reader = db.connect().unwrap();
    reader.execute("BEGIN").unwrap();
    let original = query(&reader, "SELECT * FROM c ORDER BY k");
    conn.execute("BEGIN; SAVEPOINT s; DROP TABLE p").unwrap();
    assert_eq!(query(&conn, "SELECT count(*) FROM c"), vec![vec![json!(0)]]);
    conn.execute("ROLLBACK TO s; RELEASE s; COMMIT").unwrap();
    assert_eq!(
        query(&conn, "SELECT * FROM c INDEXED BY by_parent ORDER BY k"),
        original
    );
    conn.execute("DROP TABLE p").unwrap();
    assert_eq!(query(&reader, "SELECT * FROM c ORDER BY k"), original);
    reader.execute("COMMIT").unwrap();
    let reopened = db.connect().unwrap();
    assert_eq!(
        query(&reopened, "SELECT count(*) FROM c"),
        vec![vec![json!(0)]]
    );
    assert!(reopened.execute("SELECT * FROM p").is_err());
    assert_eq!(
        query(&reopened, "PRAGMA integrity_check"),
        vec![vec![json!("ok")]]
    );
}
