use super::*;

#[test]
fn sql_long_lived_connections_preserve_rows_and_indexes_across_worker_reuse() {
    let db = database();
    let a = db.connect().unwrap();
    let b = db.connect().unwrap();
    a.execute(
        "CREATE TABLE t(id INTEGER PRIMARY KEY, value INTEGER UNIQUE); INSERT INTO t VALUES(1,0)",
    )
    .unwrap();
    let mut expected = 0;
    for iteration in 0..600 {
        if iteration % 20 == 0 {
            a.execute("BEGIN; UPDATE t SET value=value+1").unwrap();
            assert_eq!(
                query(&b, "SELECT value FROM t"),
                vec![vec![json!(expected)]]
            );
            if iteration % 40 == 0 {
                a.execute("COMMIT").unwrap();
                expected += 1;
            } else {
                a.execute("ROLLBACK").unwrap();
            }
        }
        let connection = if iteration % 2 == 0 { &a } else { &b };
        assert_eq!(
            query(
                connection,
                &format!("SELECT id,value FROM t WHERE value={expected}")
            ),
            vec![vec![json!(1), json!(expected)]],
            "iteration {iteration}"
        );
    }
    drop((a, b));
    let reopened = db.connect().unwrap();
    assert_eq!(
        query(&reopened, "SELECT value FROM t ORDER BY value"),
        vec![vec![json!(expected)]]
    );
}
