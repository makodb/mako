use super::*;
use turso_core::StepResult;

const SETUP: &str = "PRAGMA foreign_keys=ON; CREATE TABLE t(id INTEGER PRIMARY KEY,k TEXT UNIQUE,n TEXT NOT NULL,c INTEGER CONSTRAINT positive CHECK(c>0)); INSERT INTO t VALUES(1,'key','n',1); CREATE TABLE marker(v); CREATE TABLE guarded(v); CREATE TRIGGER guard BEFORE INSERT ON guarded BEGIN SELECT RAISE(ABORT,'blocked'); END; CREATE TABLE strict_t(v INTEGER) STRICT; CREATE TABLE parent(id INTEGER PRIMARY KEY); CREATE TABLE child(v REFERENCES parent); BEGIN; INSERT INTO marker VALUES('prior')";
const CASES: &[(&str, i32, &str)] = &[
    (
        "INSERT INTO t VALUES(1,'new','n',1)",
        1555,
        "UNIQUE constraint failed: t.id",
    ),
    (
        "INSERT INTO t VALUES(2,'key','n',1)",
        2067,
        "UNIQUE constraint failed: t.k",
    ),
    (
        "INSERT INTO t VALUES(2,'new',NULL,1)",
        1299,
        "NOT NULL constraint failed: t.n",
    ),
    (
        "INSERT INTO t VALUES(2,'new','n',0)",
        275,
        "CHECK constraint failed: positive",
    ),
    ("INSERT INTO guarded VALUES(1)", 1811, "blocked"),
    (
        "INSERT INTO strict_t VALUES('text')",
        3091,
        "cannot store TEXT value in INTEGER column strict_t.v",
    ),
    (
        "INSERT INTO child VALUES(42)",
        787,
        "FOREIGN KEY constraint failed",
    ),
];

#[test]
fn sql_constraint_codes_and_messages_preserve_statement_undo() {
    let backend = Arc::new(support::Cluster::new_sql());
    for mode in 0..3 {
        for (i, (sql, extended, message)) in CASES.iter().enumerate() {
            let mut namespace = [12; 16];
            namespace[0] = mode;
            namespace[1] = i as u8;
            let db = Database::new(backend.clone(), 1, namespace);
            db.initialize().unwrap();
            let conn = db.connect().unwrap();
            conn.execute(SETUP).unwrap();
            let error = match mode {
                0 => conn.execute(sql).unwrap_err(),
                1 => conn.prepare(sql).unwrap().step().unwrap_err(),
                _ => conn
                    .prepare(sql)
                    .unwrap()
                    .run_with_row_callback(|_| Ok(()))
                    .unwrap_err(),
            };
            assert_eq!(error.sqlite_result_code(), 19, "{sql}");
            assert_eq!(
                error.sqlite_extended_result_code(),
                *extended,
                "{sql}: {error}"
            );
            assert_eq!(error.to_string(), *message, "{sql}");
            assert!(!conn.get_auto_commit());
            conn.execute("COMMIT").unwrap();
            assert_eq!(
                query(&conn, "SELECT v FROM marker"),
                vec![vec![json!("prior")]]
            );
            assert_eq!(
                query(&conn, "SELECT id,k,n,c FROM t"),
                vec![vec![json!(1), json!("key"), json!("n"), json!(1)]]
            );
            for table in ["guarded", "strict_t", "child"] {
                assert_eq!(
                    query(&conn, &format!("SELECT count(*) FROM {table}")),
                    vec![vec![json!(0)]]
                );
            }
        }
    }
}

#[test]
fn sql_deferred_constraint_code_keeps_transaction_for_repair() {
    let db = database();
    let conn = db.connect().unwrap();
    conn.execute("PRAGMA foreign_keys=ON; CREATE TABLE p(id INTEGER PRIMARY KEY); CREATE TABLE d(v REFERENCES p DEFERRABLE INITIALLY DEFERRED); BEGIN; INSERT INTO d VALUES(9)").unwrap();
    let mut commit = conn.prepare("COMMIT").unwrap();
    let error = commit.step().unwrap_err();
    assert_eq!(error.sqlite_result_code(), 19);
    assert_eq!(error.sqlite_extended_result_code(), 787);
    assert_eq!(error.to_string(), "FOREIGN KEY constraint failed");
    assert!(!conn.get_auto_commit());
    // Turso's Rust reset clears execution state. SQLite's C reset additionally
    // reports the previous step error; that C API contract is not claimed here.
    commit.reset().unwrap();
    conn.execute("INSERT INTO p VALUES(9)").unwrap();
    assert!(matches!(commit.step().unwrap(), StepResult::Done));
    assert!(conn.get_auto_commit());
    assert_eq!(query(&conn, "SELECT v FROM d"), vec![vec![json!(9)]]);
}
