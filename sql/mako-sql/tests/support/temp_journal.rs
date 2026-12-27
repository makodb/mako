use super::*;
use mako_sql::JournalPolicy;

fn temp_mode(conn: &Connection, sql: &str, expected: &str) {
    let autocommit = conn.get_auto_commit();
    assert_eq!(query(conn, sql), vec![vec![json!(expected)]], "{sql}");
    assert_eq!(conn.get_auto_commit(), autocommit, "{sql}");
}

#[test]
fn sql_temp_journal_changes_keep_main_writer_and_readonly_ownership_independent() {
    let db = database();
    let owner = db.connect().unwrap();
    owner
        .execute("CREATE TABLE t(k); INSERT INTO t VALUES(7)")
        .unwrap();
    for (store, initial) in [("FILE", "delete"), ("MEMORY", "memory")] {
        let conn = db.connect_readonly().unwrap();
        conn.execute(format!("PRAGMA temp_store={store}; CREATE TEMP TABLE scratch(k); INSERT INTO scratch VALUES(1)")).unwrap();
        owner.execute("BEGIN IMMEDIATE").unwrap();
        temp_mode(&conn, "PRAGMA temp.journal_mode", initial);
        temp_mode(&conn, "PRAGMA temp.journal_mode=OFF", "off");
        conn.execute("BEGIN; SAVEPOINT original; INSERT INTO scratch VALUES(2); ROLLBACK TO original; RELEASE original; COMMIT").unwrap();
        conn.execute("PRAGMA query_only=ON").unwrap();
        temp_mode(&conn, "PRAGMA temp.journal_mode=MEMORY", "memory");
        temp_mode(&conn, "PRAGMA main.journal_mode", "wal");
        assert_eq!(query(&conn, "SELECT * FROM scratch"), vec![vec![json!(1)]]);
        assert_eq!(query(&conn, "SELECT * FROM main.t"), vec![vec![json!(7)]]);
        assert_eq!(
            conn.execute("INSERT INTO main.t VALUES(8)")
                .unwrap_err()
                .sqlite_extended_result_code(),
            8
        );
        owner.execute("ROLLBACK").unwrap();
        assert_clean(&owner);
    }
}

#[test]
fn sql_temp_journal_modification_survives_schema_undo_until_whole_transaction_completion() {
    let db = database();
    for (store, initial) in [("FILE", "delete"), ("MEMORY", "memory")] {
        for complete in ["COMMIT", "ROLLBACK"] {
            let conn = db.connect().unwrap();
            conn.execute(format!("PRAGMA temp_store={store}; BEGIN; SAVEPOINT original; CREATE TEMP TABLE discarded(k); ROLLBACK TO original; RELEASE original")).unwrap();
            temp_mode(&conn, "PRAGMA temp.journal_mode=OFF", initial);
            conn.execute(complete).unwrap();
            temp_mode(&conn, "PRAGMA temp.journal_mode=OFF", "off");
            assert!(conn.prepare("SELECT * FROM discarded").is_err());
            conn.execute("CREATE TEMP TABLE scratch(k INTEGER PRIMARY KEY,v); INSERT INTO scratch VALUES(1,'a'); BEGIN; SAVEPOINT original").unwrap();
            assert_eq!(
                conn.execute("INSERT INTO scratch VALUES(2,'b'),(1,'duplicate')")
                    .unwrap_err()
                    .sqlite_extended_result_code(),
                1555
            );
            conn.execute("ROLLBACK TO original; RELEASE original")
                .unwrap();
            temp_mode(&conn, "PRAGMA temp.journal_mode=MEMORY", "off");
            conn.execute(complete).unwrap();
            temp_mode(&conn, "PRAGMA temp.journal_mode=MEMORY", "memory");
            assert_eq!(
                query(&conn, "SELECT * FROM scratch"),
                vec![vec![json!(1), json!("a")]]
            );
            assert_clean(&conn);
        }
    }
}

#[test]
fn sql_temp_header_changes_reprepare_older_global_journal_setters() {
    let db = Database::new(Arc::new(support::Cluster::new_sql()), 1, [7; 16]);
    db.initialize_with_policy(JournalPolicy::Rollback).unwrap();
    for (action, expected) in [
        ("PRAGMA temp.journal_mode", "delete"),
        ("CREATE TEMP TABLE scratch(k)", "persist"),
        ("PRAGMA temp.user_version=7", "persist"),
    ] {
        let conn = db.connect().unwrap();
        conn.execute("PRAGMA temp_store=FILE").unwrap();
        let mut setter = conn.prepare("PRAGMA journal_mode=PERSIST").unwrap();
        conn.execute(action).unwrap();
        setter.run_ignore_rows().unwrap();
        setter.reset().unwrap();
        temp_mode(&conn, "PRAGMA temp.journal_mode", expected);
        setter.run_ignore_rows().unwrap();
        setter.reset().unwrap();
        temp_mode(&conn, "PRAGMA temp.journal_mode", "persist");
        temp_mode(&conn, "PRAGMA main.journal_mode", "persist");
        drop(setter);
        assert_clean(&conn);
    }
}
