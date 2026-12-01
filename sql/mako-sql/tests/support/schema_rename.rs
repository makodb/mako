use super::*;

const SCHEMA: &str = "SELECT type,name,sql FROM sqlite_schema ORDER BY type,name";

fn renamed_definition(suffix: &str) -> String {
    format!(
        "CREATE TABLE \"MiXeD\"(k INTEGER PRIMARY KEY, Renamed TEXT /* keep */ UNIQUE,b){suffix}"
    )
}
fn check_renamed(conn: &Connection, suffix: &str) {
    assert_eq!(
        query(
            conn,
            "SELECT sql FROM sqlite_schema WHERE type='table' AND name='MiXeD'"
        ),
        vec![vec![json!(renamed_definition(suffix))]]
    );
    assert_eq!(
        query(
            conn,
            "SELECT count(*) FROM sqlite_schema WHERE name='Camel' OR tbl_name='Camel'"
        ),
        vec![vec![json!(0)]]
    );
    assert_eq!(
        query(conn, "PRAGMA integrity_check"),
        vec![vec![json!("ok")]]
    );
}

#[test]
fn sql_source_renames_preserve_indexes_triggers_savepoints_and_reopened_schema() {
    let cluster = Arc::new(support::Cluster::new_sql());
    for (number, suffix) in ["", " WITHOUT ROWID"].into_iter().enumerate() {
        let db = Database::new(cluster.clone(), 1, (number as u128 + 1).to_be_bytes());
        db.initialize().unwrap();
        let conn = db.connect().unwrap();
        let definition = format!(
            "CREATE TABLE Camel(k INTEGER PRIMARY KEY, a TEXT /* keep */ UNIQUE,b){suffix}"
        );
        conn.execute(format!("{definition}; CREATE TABLE log(v); CREATE TRIGGER tr AFTER INSERT ON Camel BEGIN INSERT INTO log VALUES(new.a); END; CREATE VIEW v AS SELECT k,a FROM Camel; INSERT INTO Camel VALUES(1,'x',10)")).unwrap();
        assert_eq!(
            query(
                &conn,
                "SELECT sql FROM sqlite_schema WHERE type='table' AND name='Camel'"
            ),
            vec![vec![json!(definition)]]
        );
        let before = query(&conn, SCHEMA);
        let mut prepared = conn.prepare("SELECT a FROM Camel WHERE k=1").unwrap();
        conn.execute("BEGIN; SAVEPOINT s; ALTER TABLE Camel RENAME TO MiXeD; ALTER TABLE MiXeD RENAME a TO Renamed; INSERT INTO MiXeD VALUES(2,'undone',20)").unwrap();
        check_renamed(&conn, suffix);
        conn.execute("ROLLBACK TO s; RELEASE s; COMMIT").unwrap();
        assert_eq!(query(&conn, SCHEMA), before);
        assert_eq!(query(&conn, "SELECT v FROM log"), vec![vec![json!("x")]]);
        assert_eq!(statement_rows(&mut prepared), vec![vec![json!("x")]]);
        prepared.reset().unwrap();
        conn.execute("BEGIN; ALTER TABLE Camel RENAME TO MiXeD; ALTER TABLE MiXeD RENAME a TO Renamed; INSERT INTO MiXeD VALUES(2,'y',20); COMMIT").unwrap();
        check_renamed(&conn, suffix);
        assert_eq!(
            query(&conn, "SELECT k FROM MiXeD WHERE Renamed='y'"),
            vec![vec![json!(2)]]
        );
        assert_eq!(
            query(&conn, "SELECT Renamed FROM v ORDER BY k"),
            vec![vec![json!("x")], vec![json!("y")]]
        );
        let failed = conn
            .execute("INSERT INTO MiXeD VALUES(3,'y',30)")
            .unwrap_err();
        assert_eq!(failed.sqlite_extended_result_code(), 2067);
        assert_eq!(
            query(&conn, "SELECT v FROM log ORDER BY rowid"),
            vec![vec![json!("x")], vec![json!("y")]]
        );
        assert!(prepared.step().is_err());
        drop(prepared);
        assert_clean(&conn);
        let expected = query(&conn, SCHEMA);
        drop(conn);
        let reopened = db.connect().unwrap();
        assert_eq!(query(&reopened, SCHEMA), expected);
        check_renamed(&reopened, suffix);
        assert_eq!(
            query(&reopened, "SELECT k FROM MiXeD WHERE Renamed='y'"),
            vec![vec![json!(2)]]
        );
        assert_clean(&reopened);
    }
}

#[cfg(feature = "test-hooks")]
#[test]
fn sql_source_renames_and_rows_resolve_the_original_unknown_commit_once() {
    let cluster = Arc::new(support::Cluster::new_sql());
    for (number, suffix) in ["", " WITHOUT ROWID"].into_iter().enumerate() {
        let db = Database::new(cluster.clone(), 1, (number as u128 + 1).to_be_bytes());
        db.initialize().unwrap();
        let conn = db.connect().unwrap();
        conn.execute(format!("CREATE TABLE Camel(k INTEGER PRIMARY KEY, a TEXT /* keep */ UNIQUE,b){suffix}; INSERT INTO Camel VALUES(1,'x',10)")).unwrap();
        conn.execute("BEGIN; ALTER TABLE Camel RENAME TO MiXeD; ALTER TABLE MiXeD RENAME a TO Renamed; INSERT INTO MiXeD VALUES(2,'once',20)").unwrap();
        mako_kv::runtime::drop_next_commit_reply();
        assert!(conn.execute("COMMIT").is_err());
        let error = conn.last_storage_error().unwrap();
        assert_eq!(error.kind(), mako_kv::ErrorKind::UnknownCommit);
        let original = error.transaction_id().unwrap();
        assert_eq!(db.resolve(original).unwrap(), Outcome::Commit);
        assert!(conn
            .execute("ALTER TABLE MiXeD RENAME TO replayed")
            .is_err());
        assert_eq!(
            conn.last_storage_error().unwrap().transaction_id(),
            Some(original)
        );
        let check = db.connect().unwrap();
        check_renamed(&check, suffix);
        assert_eq!(
            query(&check, "SELECT k FROM MiXeD WHERE Renamed='once'"),
            vec![vec![json!(2)]]
        );
        assert_eq!(
            query(&check, "SELECT count(*) FROM MiXeD"),
            vec![vec![json!(2)]]
        );
        assert_eq!(db.resolve(original).unwrap(), Outcome::Commit);
        assert_clean(&check);
    }
}
