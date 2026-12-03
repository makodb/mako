use super::*;

#[test]
fn statistics_choose_an_index_on_the_current_connection() {
    statistics_history(false);
}

#[test]
fn statistics_reload_when_the_sql_database_is_reopened() {
    statistics_history(true);
}

fn statistics_history(reopen: bool) {
    let cluster = Arc::new(support::Cluster::new_sql());
    for (case, records) in [
        "('t','ia','2000 2000'),('t','ib','2000 1')",
        "(123,'x','10 1'),(1.5,'x','10 1'),(X'fffe','x','10 1'),('t','ia','2000 2000'),('t','ib','2000 1')",
        "(X'74',X'6961',X'323030302032303030'),(X'74',X'6962',X'323030302031')",
    ]
    .into_iter()
    .enumerate()
    {
        let namespace = [90 + case as u8; 16];
        let db = Database::new(cluster.clone(), 1, namespace);
        db.initialize().unwrap();
        let conn = db.connect().unwrap();
        conn.execute(format!(
            "CREATE TABLE t(a,b); CREATE INDEX ia ON t(a); CREATE INDEX ib ON t(b); \
             CREATE TABLE other(x); INSERT INTO t VALUES(1,6),(1,8),(2,9); ANALYZE; \
             DELETE FROM sqlite_stat1; INSERT INTO sqlite_stat1 VALUES {records}; ANALYZE other"
        ))
        .unwrap();
        let conn = if reopen {
            drop(conn);
            drop(db);
            // A fresh SQL frontend must reconstruct the statistics from Mako.
            Database::new(cluster.clone(), 1, namespace)
                .connect()
                .unwrap()
        } else {
            conn
        };
        let plan = query(
            &conn,
            "EXPLAIN QUERY PLAN SELECT * FROM t WHERE a=1 AND b>5",
        );
        assert_eq!(plan.len(), 1);
        assert_eq!(plan[0][3], json!("SEARCH t USING INDEX ib (b>?)"));
        assert_eq!(
            query(&conn, "SELECT b FROM t WHERE a=1 AND b>5 ORDER BY b"),
            vec![vec![json!(6)], vec![json!(8)]]
        );
        assert_eq!(
            query(&conn, "SELECT CAST(idx AS TEXT),CAST(stat AS TEXT) FROM sqlite_stat1 WHERE CAST(tbl AS TEXT)='t' ORDER BY 1"),
            vec![
                vec![json!("ia"), json!("2000 2000")],
                vec![json!("ib"), json!("2000 1")]
            ]
        );
    }
}
