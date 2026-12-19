//! Shared SQL interruption checks for the KV model and a remote unique index.
use mako_sql::{Connection, StepResult};

fn interrupt_after_first_row(conn: &Connection, sql: &str) {
    let mut statement = conn.prepare(sql).unwrap();
    assert!(matches!(statement.step().unwrap(), StepResult::Row));
    conn.interrupt();
    assert!(matches!(statement.step().unwrap(), StepResult::Interrupt));
}

pub fn interrupt_index_operations(conn: &Connection) {
    // A read interruption leaves the earlier transaction and savepoint live.
    conn.execute("BEGIN; UPDATE t SET k='kept',v=v+1 WHERE id=1; SAVEPOINT s")
        .unwrap();
    interrupt_after_first_row(conn, "SELECT id FROM t INDEXED BY t_k ORDER BY k");
    assert!(!conn.get_auto_commit());
    conn.execute("RELEASE s; COMMIT").unwrap();
    assert!(conn.get_auto_commit());

    // An interrupted RETURNING writer rolls back the entire transaction,
    // including catalog changes and rows staged before the savepoint.
    conn.execute("BEGIN; CREATE TABLE discarded(v); INSERT INTO discarded VALUES(1); UPDATE t SET k='lost' WHERE id=1; SAVEPOINT s").unwrap();
    interrupt_after_first_row(
        conn,
        "UPDATE t SET k='moved-' || k,v=v+100 WHERE id<=3 RETURNING id",
    );
    assert!(conn.get_auto_commit());
    assert!(conn.execute("ROLLBACK TO s").is_err());
    assert!(conn.execute("SELECT * FROM discarded").is_err());
    // Reuse both the connection and a key that was part of the rolled-back update.
    conn.execute("INSERT INTO t VALUES(129,'lost',1290)")
        .unwrap();
}

pub const CHECK: &str =
    "SELECT id,v FROM t INDEXED BY t_k WHERE k IN ('kept','k002','k003','lost') ORDER BY id";
