use super::*;
use turso_core::StepResult;

#[test]
fn sql_header_rows_and_schema_share_commit_rollback_and_interrupt() {
    for finish in 0..3 {
        let db = database();
        let a = db.connect().unwrap();
        a.execute("CREATE TABLE t(v); INSERT INTO t VALUES(1),(10)")
            .unwrap();
        let mut transition = a.prepare("PRAGMA journal_mode=DELETE").unwrap();
        assert!(matches!(transition.step().unwrap(), StepResult::Row));
        a.execute("INSERT INTO t VALUES(2); CREATE TABLE marker(v); INSERT INTO marker VALUES(7)")
            .unwrap();
        match finish {
            0 => assert!(matches!(transition.step().unwrap(), StepResult::Done)),
            1 => a.execute("BEGIN; ROLLBACK").unwrap(),
            _ => {
                a.interrupt();
                assert!(matches!(transition.step().unwrap(), StepResult::Interrupt));
            }
        }
        drop(transition);
        let b = db.connect().unwrap();
        assert_eq!(
            query(&b, "PRAGMA journal_mode"),
            vec![vec![json!(if finish == 0 { "delete" } else { "wal" })]]
        );
        assert_eq!(
            query(&b, "SELECT sum(v) FROM t"),
            vec![vec![json!(if finish == 0 { 13 } else { 11 })]]
        );
        assert_eq!(
            query(&b, "SELECT count(*) FROM sqlite_schema WHERE name='marker'"),
            vec![vec![json!(if finish == 0 { 1 } else { 0 })]]
        );
        if finish == 0 {
            assert_eq!(query(&b, "SELECT v FROM marker"), vec![vec![json!(7)]]);
        }
    }
}
