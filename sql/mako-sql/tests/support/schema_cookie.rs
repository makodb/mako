use super::*;
use mako_sql::{JournalPolicy, StepResult};

fn setup(policy: JournalPolicy) -> Database {
    let db = Database::new(Arc::new(support::Cluster::new_sql()), 1, [7; 16]);
    db.initialize_with_policy(policy).unwrap();
    db.connect()
        .unwrap()
        .execute("CREATE TABLE t(v); INSERT INTO t VALUES(1),(2),(3)")
        .unwrap();
    db
}
fn cookie(conn: &Connection, expected: i64) {
    assert_eq!(
        query(conn, "PRAGMA schema_version"),
        vec![vec![json!(expected)]]
    );
}
fn values_and_wrap(policy: JournalPolicy) {
    let db = setup(policy);
    let conn = db.connect().unwrap();
    for (literal, expected) in [
        ("91", 91),
        ("0", 0),
        ("-1", -1),
        ("2147483647", 2147483647),
        ("-2147483648", -2147483648),
        ("2147483648", 0),
        ("-2147483649", 0),
        ("4294967295", 0),
        ("8.192e3", 8),
        ("-8.192e3", -8),
        ("'17x'", 17),
        ("'  -19 '", 0),
        ("'abc'", 0),
        ("off", 0),
        ("on", 0),
        ("0x20", 32),
        ("'0x20'", 32),
        ("''", 0),
        ("+0x20", 32),
        ("-0x20", 0),
        ("'0x7fffffff'", 2147483647),
        ("'0x80000000'", 0),
        ("'0x0010rest'", 16),
        ("'1_000'", 1),
        ("'00000000000002147483647'", 2147483647),
        ("'00000000000002147483648'", 0),
        ("'2147483647x'", 2147483647),
        ("'-.1'", 0),
        ("'.1'", 0),
        ("'12''34'", 12),
    ] {
        conn.execute(format!("PRAGMA schema_version={literal}"))
            .unwrap();
        cookie(&conn, expected);
        cookie(&db.connect().unwrap(), expected);
    }
    assert_eq!(
        conn.execute("PRAGMA schema_version=1_000")
            .unwrap_err()
            .sqlite_extended_result_code(),
        1
    );
    cookie(&conn, 12);
    for ddl in [
        "CREATE INDEX t_v ON t(v)",
        "DROP INDEX t_v",
        "ALTER TABLE t ADD COLUMN n",
        "CREATE VIEW v AS SELECT v FROM t",
        "DROP VIEW v",
        "CREATE TRIGGER tr AFTER INSERT ON t BEGIN SELECT 1; END",
        "DROP TRIGGER tr",
        "CREATE TABLE u(v)",
        "DROP TABLE u",
    ] {
        conn.execute("PRAGMA schema_version=2147483647").unwrap();
        conn.execute(ddl).unwrap();
        cookie(&conn, -2147483648);
        cookie(&db.connect().unwrap(), -2147483648);
    }
    conn.execute("PRAGMA schema_version=-1; CREATE TABLE z(v)")
        .unwrap();
    cookie(&conn, 0);
    cookie(&db.connect().unwrap(), 0);
    conn.execute("INSERT INTO z VALUES(4)").unwrap();
    assert_eq!(
        query(&db.connect().unwrap(), "SELECT v FROM z"),
        vec![vec![json!(4)]]
    );
}
fn rollback_and_reprepare(policy: JournalPolicy) {
    let db = setup(policy);
    let conn = db.connect().unwrap();
    let peer = db.connect().unwrap();
    let mut prepared = peer.prepare("SELECT v FROM t ORDER BY v").unwrap();
    conn.execute("PRAGMA schema_version=17; BEGIN; PRAGMA schema_version=3; SAVEPOINT s; PRAGMA schema_version=-1").unwrap();
    cookie(&conn, -1);
    conn.execute("ROLLBACK TO s").unwrap();
    cookie(&conn, 3);
    conn.execute("ROLLBACK").unwrap();
    cookie(&conn, 17);
    cookie(&peer, 17);
    assert!(matches!(prepared.step().unwrap(), StepResult::Row));
    assert_eq!(prepared.row().unwrap().get::<i64>(0).unwrap(), 1);
    prepared.reset().unwrap();
    conn.execute("PRAGMA schema_version=0; ALTER TABLE t ADD COLUMN n DEFAULT 9")
        .unwrap();
    assert_eq!(
        query(&peer, "SELECT n FROM t WHERE v=1"),
        vec![vec![json!(9)]]
    );
    assert!(matches!(prepared.step().unwrap(), StepResult::Row));
    assert_eq!(prepared.row().unwrap().get::<i64>(0).unwrap(), 1);
    prepared.reset().unwrap();
    let mut active = conn.prepare("SELECT v FROM t ORDER BY rowid").unwrap();
    assert!(matches!(active.step().unwrap(), StepResult::Row));
    conn.execute("PRAGMA schema_version=4").unwrap();
    assert_eq!(active.row().unwrap().get::<i64>(0).unwrap(), 1);
    for v in [2, 3] {
        assert!(matches!(active.step().unwrap(), StepResult::Row));
        assert_eq!(active.row().unwrap().get::<i64>(0).unwrap(), v);
    }
    assert!(matches!(active.step().unwrap(), StepResult::Done));
    cookie(&peer, 4);
    conn.execute(
        "BEGIN; SAVEPOINT s; PRAGMA schema_version=-1; CREATE TABLE rejected(v); ROLLBACK TO s",
    )
    .unwrap();
    cookie(&conn, 4);
    assert!(conn.prepare("SELECT * FROM rejected").is_err());
    conn.execute("INSERT INTO t(v) VALUES(4); RELEASE s; COMMIT")
        .unwrap();
    cookie(&peer, 4);
    assert_eq!(query(&peer, "SELECT count(*) FROM t"), vec![vec![json!(4)]]);
    for savepoint in [false, true] {
        for same in [false, true] {
            conn.execute("PRAGMA schema_version=17; BEGIN").unwrap();
            if savepoint {
                conn.execute("SAVEPOINT cookie_change").unwrap();
            }
            let mut reader = conn.prepare("SELECT v FROM t ORDER BY rowid").unwrap();
            assert!(matches!(reader.step().unwrap(), StepResult::Row));
            conn.execute(if same {
                "PRAGMA schema_version=17"
            } else {
                "PRAGMA schema_version=91"
            })
            .unwrap();
            conn.execute(if savepoint {
                "ROLLBACK TO cookie_change"
            } else {
                "ROLLBACK"
            })
            .unwrap();
            assert_eq!(
                reader.step().unwrap_err().sqlite_extended_result_code(),
                516
            );
            reader.reset().unwrap();
            assert!(matches!(reader.step().unwrap(), StepResult::Row));
            assert_eq!(reader.row().unwrap().get::<i64>(0).unwrap(), 1);
            drop(reader);
            cookie(&conn, 17);
            if savepoint {
                conn.execute("ROLLBACK").unwrap();
            }
        }
    }
}
fn readonly(policy: JournalPolicy) {
    let db = setup(policy);
    let writer = db.connect().unwrap();
    writer.execute("PRAGMA schema_version=91").unwrap();
    let ro = db.connect_readonly().unwrap();
    ro.execute("PRAGMA query_only=OFF; BEGIN; SAVEPOINT s")
        .unwrap();
    assert_eq!(
        ro.execute("PRAGMA schema_version=7")
            .unwrap_err()
            .sqlite_extended_result_code(),
        8
    );
    cookie(&ro, 91);
    ro.execute("ROLLBACK TO s; RELEASE s; COMMIT").unwrap();
    let mut prepared = writer.prepare("PRAGMA schema_version=7").unwrap();
    writer.execute("PRAGMA query_only=ON").unwrap();
    assert_eq!(
        prepared.step().unwrap_err().sqlite_extended_result_code(),
        8
    );
    cookie(&writer, 91);
    assert_eq!(
        writer
            .execute("PRAGMA schema_version=7")
            .unwrap_err()
            .sqlite_extended_result_code(),
        8
    );
    writer.execute("PRAGMA query_only=OFF").unwrap();
    prepared.reset().unwrap();
    assert!(matches!(prepared.step().unwrap(), StepResult::Done));
    cookie(&writer, 7);
    cookie(&ro, 7);
}

#[test]
fn sql_schema_cookie_wal_values_wrap_and_reopen() {
    values_and_wrap(JournalPolicy::Wal);
}
#[test]
fn sql_schema_cookie_rollback_values_wrap_and_reopen() {
    values_and_wrap(JournalPolicy::Rollback);
}
#[test]
fn sql_schema_cookie_wal_rollback_and_reprepare() {
    rollback_and_reprepare(JournalPolicy::Wal);
}
#[test]
fn sql_schema_cookie_rollback_rollback_and_reprepare() {
    rollback_and_reprepare(JournalPolicy::Rollback);
}
#[test]
fn sql_schema_cookie_wal_readonly_and_query_only() {
    readonly(JournalPolicy::Wal);
}
#[test]
fn sql_schema_cookie_rollback_readonly_and_query_only() {
    readonly(JournalPolicy::Rollback);
}
