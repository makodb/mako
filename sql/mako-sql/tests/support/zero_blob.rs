//! Lazy BLOBs use the same logical table and index records as ordinary BLOBs.
use super::*;
use mako_sql::{JournalPolicy, StepResult};
use std::num::NonZeroUsize;

#[test]
fn wal_restart() {
    restart(JournalPolicy::Wal);
}

#[test]
fn rollback_restart() {
    restart(JournalPolicy::Rollback);
}

fn restart(policy: JournalPolicy) {
    let cluster = Arc::new(support::Cluster::new_sql());
    let db = Database::new(cluster.clone(), 1, [7; 16]);
    db.initialize_with_policy(policy).unwrap();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE z(id INTEGER PRIMARY KEY, b BLOB UNIQUE)")
        .unwrap();
    conn.execute("BEGIN").unwrap();
    for (id, length) in [0, 1, 257, 8192].into_iter().enumerate() {
        let mut statement = conn.prepare("INSERT INTO z VALUES(?1,?2)").unwrap();
        statement
            .bind_at(
                NonZeroUsize::new(1).unwrap(),
                mako_sql::Value::from_i64(id as i64),
            )
            .unwrap();
        statement
            .bind_zeroblob_at(NonZeroUsize::new(2).unwrap(), length)
            .unwrap();
        assert!(matches!(statement.step().unwrap(), StepResult::Done));
    }
    conn.execute("SAVEPOINT discard; INSERT INTO z VALUES(99,zeroblob(13)); UPDATE z SET b=zeroblob(23) WHERE id=2; ROLLBACK TO discard; RELEASE discard; COMMIT").unwrap();
    conn.execute(
        "BEGIN; DELETE FROM z WHERE id=3; INSERT INTO z VALUES(98,zeroblob(19)); ROLLBACK",
    )
    .unwrap();
    verify(&conn);
    drop(conn);
    drop(db);
    let cluster = Arc::try_unwrap(cluster)
        .ok()
        .expect("closed handles must release the runtime");
    let db = Database::new(Arc::new(cluster.reopen()), 1, [7; 16]);
    db.initialize_with_policy(policy).unwrap();
    let conn = db.connect().unwrap();
    verify(&conn);
    assert_clean(&conn);
}

fn verify(conn: &Connection) {
    assert_eq!(
        query(
            conn,
            "SELECT id,typeof(b),length(b),b=zeroblob(length(b)) FROM z ORDER BY id"
        ),
        [0, 1, 257, 8192]
            .into_iter()
            .enumerate()
            .map(|(id, length)| vec![json!(id), json!("blob"), json!(length), json!(1)])
            .collect::<Vec<_>>()
    );
    assert_eq!(
        query(conn, "SELECT id FROM z WHERE b=zeroblob(257)"),
        vec![vec![json!(2)]]
    );
    assert_eq!(
        query(conn, "SELECT count(*) FROM z WHERE id>=zeroblob(0)"),
        vec![vec![json!(0)]]
    );
    assert_eq!(
        query(conn, "SELECT count(*) FROM z WHERE id>zeroblob(1)"),
        vec![vec![json!(0)]]
    );
}

#[test]
fn bound_rowid_seek_and_index_order() {
    let db = database();
    let conn = db.connect().unwrap();
    conn.execute("CREATE TABLE z(id INTEGER PRIMARY KEY,b BLOB); CREATE INDEX zb ON z(b); INSERT INTO z VALUES(-3,x''),(0,x'00'),(7,x'0000'),(9223372036854775807,x'01')").unwrap();
    for length in [0, 1, 16] {
        for predicate in [
            "id < ?1", "id <= ?1", "id > ?1", "id >= ?1", "id = ?1", "id != ?1", "b < ?1",
            "b <= ?1", "b > ?1", "b >= ?1", "b = ?1", "b != ?1",
        ] {
            let sql = format!("SELECT id FROM z WHERE {predicate} ORDER BY id");
            let mut expected = Vec::new();
            for lazy in [false, true] {
                let mut statement = conn.prepare(&sql).unwrap();
                let value = if lazy {
                    mako_sql::Value::ZeroBlob(length)
                } else {
                    mako_sql::Value::from_slice(&vec![0; length as usize]).unwrap()
                };
                statement
                    .bind_at(NonZeroUsize::new(1).unwrap(), value)
                    .unwrap();
                let mut rows = Vec::new();
                loop {
                    match statement.step().unwrap() {
                        StepResult::Row => {
                            rows.push(statement.row().unwrap().get::<i64>(0).unwrap())
                        }
                        StepResult::Done => break,
                        other => panic!("unexpected step {other:?}"),
                    }
                }
                if lazy {
                    assert_eq!(rows, expected, "{predicate}, length={length}");
                } else {
                    expected = rows;
                }
            }
        }
    }
    assert_clean(&conn);
}
