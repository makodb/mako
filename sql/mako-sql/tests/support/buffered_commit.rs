//! The last buffered writer owns the implicit commit, even when it started second.
use mako_sql::{Connection, Statement, StepResult};

pub const CHECK: &str =
    "SELECT id,v FROM t INDEXED BY t_k WHERE k IN ('first','second','discarded','k001','k002') ORDER BY id";

pub fn stage(conn: &Connection, older_first: bool) -> Statement {
    let mut older = conn
        .prepare("UPDATE t SET k='first',v=v+1 WHERE id=1 RETURNING v")
        .unwrap();
    assert!(matches!(older.step().unwrap(), StepResult::Row));
    assert_eq!(older.row().unwrap().get::<i64>(0).unwrap(), 11);
    let mut newer = conn
        .prepare("UPDATE t SET k='second',v=v+2 WHERE id=2 RETURNING v")
        .unwrap();
    assert!(matches!(newer.step().unwrap(), StepResult::Row));
    assert_eq!(newer.row().unwrap().get::<i64>(0).unwrap(), 22);

    let (mut first, last) = if older_first {
        (older, newer)
    } else {
        (newer, older)
    };
    first.reset().unwrap();
    let error = conn
        .execute("INSERT OR ABORT INTO t VALUES(129,'discarded',0),(130,'first',0)")
        .unwrap_err();
    assert_eq!(error.sqlite_result_code() & 255, 19);
    assert!(conn.get_auto_commit());
    last
}
