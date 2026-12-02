use super::*;
use mako_sql::JournalPolicy;
use turso_core::StepResult;

fn format_database(cluster: Arc<support::Cluster>, id: u128, policy: JournalPolicy) -> Database {
    let db = Database::new(cluster, 1, id.to_be_bytes());
    db.initialize_with_policy(policy).unwrap();
    db
}
fn page_size(conn: &Connection, sql: &str, size: u32) {
    let autocommit = conn.get_auto_commit();
    assert_eq!(query(conn, sql), vec![vec![json!(size)]], "{sql}");
    assert_eq!(conn.get_auto_commit(), autocommit, "{sql}");
}

#[test]
fn sql_page_size_preserves_temp_inheritance_and_readonly_peer_cache() {
    let db = format_database(
        Arc::new(support::Cluster::new_sql()),
        1,
        JournalPolicy::Rollback,
    );
    let a = db.connect().unwrap();
    let b = db.connect_readonly().unwrap();
    b.execute("PRAGMA page_size=16384").unwrap();
    page_size(&b, "PRAGMA page_size", 16384);
    a.execute("PRAGMA page_size=8192; CREATE TEMP TABLE scratch(a)")
        .unwrap();
    page_size(&a, "PRAGMA temp.page_size", 8192);
    a.execute("CREATE TABLE t(a); INSERT INTO t VALUES(7)")
        .unwrap();
    page_size(&b, "PRAGMA page_size", 16384);
    assert_eq!(query(&b, "SELECT * FROM t"), vec![vec![json!(7)]]);
    page_size(&b, "PRAGMA page_size", 8192);
    a.execute("PRAGMA page_size=65536").unwrap();
    page_size(&a, "PRAGMA main.page_size", 8192);
    page_size(&db.connect().unwrap(), "PRAGMA main.page_size", 8192);
    assert_clean(&a);
    assert_clean(&b);
}

#[test]
fn sql_page_size_getter_does_not_capture_a_read_view() {
    let db = format_database(
        Arc::new(support::Cluster::new_sql()),
        1,
        JournalPolicy::Rollback,
    );
    let a = db.connect().unwrap();
    let b = db.connect().unwrap();
    a.execute("PRAGMA page_size=8192; CREATE TABLE t(a); INSERT INTO t VALUES(7)")
        .unwrap();
    b.execute("BEGIN").unwrap();
    page_size(&b, "PRAGMA page_size", 4096);
    a.execute("INSERT INTO t VALUES(8)").unwrap();
    assert_eq!(
        query(&b, "SELECT * FROM t ORDER BY a"),
        vec![vec![json!(7)], vec![json!(8)]]
    );
    page_size(&b, "PRAGMA page_size", 8192);
    b.execute("ROLLBACK").unwrap();
    assert_clean(&b);
}

#[test]
fn sql_page_size_first_writer_retains_local_choice_but_full_rollback_discards_storage() {
    let cluster = Arc::new(support::Cluster::new_sql());
    for (index, finish) in ["COMMIT", "ROLLBACK", "ROLLBACK TO s; RELEASE s; COMMIT"]
        .into_iter()
        .enumerate()
    {
        let db = format_database(cluster.clone(), index as u128, JournalPolicy::Rollback);
        let a = db.connect().unwrap();
        a.execute("PRAGMA page_size=8192; BEGIN IMMEDIATE; SAVEPOINT s; CREATE TABLE t(a)")
            .unwrap();
        a.execute(finish).unwrap();
        a.execute("PRAGMA page_size=16384").unwrap();
        page_size(&a, "PRAGMA page_size", 8192);
        page_size(
            &db.connect().unwrap(),
            "PRAGMA page_size",
            if finish == "ROLLBACK" { 4096 } else { 8192 },
        );
        assert_clean(&a);
    }
}

#[test]
fn sql_page_size_materialization_survives_marks_created_before_writer_admission() {
    let cluster = Arc::new(support::Cluster::new_sql());
    for (index, start) in [
        "SAVEPOINT s",
        "BEGIN; SELECT count(*) FROM sqlite_schema; SAVEPOINT s",
    ]
    .into_iter()
    .enumerate()
    {
        let db = format_database(cluster.clone(), index as u128, JournalPolicy::Rollback);
        let a = db.connect().unwrap();
        a.execute("PRAGMA page_size=8192").unwrap();
        a.execute(start).unwrap();
        a.execute("CREATE TABLE discarded(a); ROLLBACK TO s; RELEASE s")
            .unwrap();
        if !a.get_auto_commit() {
            a.execute("COMMIT").unwrap();
        }
        assert_eq!(
            query(&a, "SELECT count(*) FROM sqlite_schema"),
            vec![vec![json!(0)]]
        );
        a.execute("PRAGMA page_size=16384").unwrap();
        page_size(&a, "PRAGMA page_size", 8192);
        page_size(&db.connect().unwrap(), "PRAGMA page_size", 8192);
        assert_clean(&a);
    }
}

#[test]
fn sql_page_size_journal_transition_and_empty_writer_materialize_the_same_format() {
    let cluster = Arc::new(support::Cluster::new_sql());
    for (index, action) in [
        "PRAGMA journal_mode=WAL",
        "BEGIN IMMEDIATE; COMMIT",
        "PRAGMA user_version=0",
    ]
    .into_iter()
    .enumerate()
    {
        let db = format_database(cluster.clone(), index as u128, JournalPolicy::Rollback);
        let a = db.connect().unwrap();
        a.execute("PRAGMA page_size=8192").unwrap();
        a.execute(action).unwrap();
        a.execute("PRAGMA page_size=16384").unwrap();
        page_size(&a, "PRAGMA page_size", 8192);
        page_size(&db.connect().unwrap(), "PRAGMA page_size", 8192);
        assert_clean(&a);
    }
}

#[cfg(feature = "test-hooks")]
#[test]
fn sql_page_size_unknown_first_commit_fences_prepared_getter_and_keeps_original_identity() {
    let db = format_database(
        Arc::new(support::Cluster::new_sql()),
        1,
        JournalPolicy::Rollback,
    );
    let a = db.connect().unwrap();
    a.execute("PRAGMA page_size=8192").unwrap();
    let mut getter = a.prepare("PRAGMA page_size").unwrap();
    a.execute("BEGIN IMMEDIATE; CREATE TABLE t(a); INSERT INTO t VALUES(7)")
        .unwrap();
    mako_kv::runtime::drop_next_commit_reply();
    assert!(a.execute("COMMIT").is_err());
    let error = a.last_storage_error().unwrap();
    assert_eq!(error.kind(), mako_kv::ErrorKind::UnknownCommit);
    let id = error.transaction_id().unwrap();
    for sql in [
        "PRAGMA page_size",
        "PRAGMA temp.page_size",
        "PRAGMA main.page_size=16384",
        "EXPLAIN PRAGMA page_size",
    ] {
        assert!(a.prepare(sql).is_err(), "{sql}");
        assert_eq!(a.last_storage_error().unwrap().transaction_id(), Some(id));
    }
    assert!(getter.step().is_err());
    assert_eq!(db.resolve(id).unwrap(), Outcome::Commit);
    drop(getter);
    assert!(a.execute("PRAGMA page_size=16384").is_err());
    assert_eq!(a.last_storage_error().unwrap().transaction_id(), Some(id));
    let check = db.connect().unwrap();
    page_size(&check, "PRAGMA page_size", 8192);
    assert_eq!(query(&check, "SELECT * FROM t"), vec![vec![json!(7)]]);
    assert_eq!(db.resolve(id).unwrap(), Outcome::Commit);
}

#[test]
fn sql_page_size_old_empty_reader_survives_first_writer_completion() {
    let db = format_database(Arc::new(support::Cluster::new_sql()), 1, JournalPolicy::Wal);
    let a = db.connect().unwrap();
    a.execute("PRAGMA page_size=8192; BEGIN").unwrap();
    let mut reader = a.prepare("SELECT count(*) FROM sqlite_schema").unwrap();
    assert!(matches!(reader.step().unwrap(), StepResult::Row));
    a.execute("COMMIT; CREATE TABLE t(a); INSERT INTO t VALUES(7)")
        .unwrap();
    page_size(&a, "PRAGMA page_size", 8192);
    let check = db.connect().unwrap();
    page_size(&check, "PRAGMA page_size", 8192);
    assert_eq!(query(&check, "SELECT * FROM t"), vec![vec![json!(7)]]);
    drop(reader);
    assert_clean(&a);
}

#[test]
fn sql_page_size_engine_restart_keeps_committed_format_and_discards_rolled_back_materialization() {
    let cluster = Arc::new(support::Cluster::new_sql());
    let committed = format_database(cluster.clone(), 1, JournalPolicy::Rollback);
    let empty = format_database(cluster.clone(), 2, JournalPolicy::Rollback);
    let a = committed.connect().unwrap();
    let b = empty.connect().unwrap();
    a.execute("PRAGMA page_size=8192; CREATE TABLE t(k PRIMARY KEY,v UNIQUE); INSERT INTO t VALUES(7,'kept')").unwrap();
    b.execute("PRAGMA page_size=16384; BEGIN IMMEDIATE; CREATE TABLE discarded(a); ROLLBACK; PRAGMA page_size=32768").unwrap();
    page_size(&b, "PRAGMA page_size", 16384);
    drop(a);
    drop(b);
    drop(committed);
    drop(empty);
    let cluster = match Arc::try_unwrap(cluster) {
        Ok(cluster) => Arc::new(cluster.reopen()),
        Err(_) => panic!("closed page-size connections retained the runtime"),
    };
    let committed = format_database(cluster.clone(), 1, JournalPolicy::Rollback);
    let empty = format_database(cluster, 2, JournalPolicy::Rollback);
    let a = committed.connect().unwrap();
    let b = empty.connect().unwrap();
    page_size(&a, "PRAGMA page_size", 8192);
    assert_eq!(
        query(&a, "SELECT k FROM t WHERE v='kept'"),
        vec![vec![json!(7)]]
    );
    page_size(&b, "PRAGMA page_size", 4096);
    assert_eq!(
        query(&b, "SELECT count(*) FROM sqlite_schema"),
        vec![vec![json!(0)]]
    );
    b.execute("PRAGMA page_size=32768; CREATE TABLE fresh(a)")
        .unwrap();
    page_size(&empty.connect().unwrap(), "PRAGMA page_size", 32768);
    assert_clean(&a);
    assert_clean(&b);
}

#[test]
fn sql_page_size_open_during_exclusion_keeps_only_committed_opening_metadata() {
    let cluster = Arc::new(support::Cluster::new_sql());
    for (id, materialized, commit) in [(40, true, true), (41, false, true), (42, false, false)] {
        let db = format_database(cluster.clone(), id, JournalPolicy::Rollback);
        let a = db.connect().unwrap();
        a.execute("PRAGMA page_size=8192").unwrap();
        if materialized {
            a.execute("CREATE TABLE t(v)").unwrap();
        }
        a.execute("BEGIN EXCLUSIVE").unwrap();
        if !materialized {
            a.execute("CREATE TABLE t(v)").unwrap();
        }
        let b = db.connect().unwrap();
        a.execute(if commit { "COMMIT" } else { "ROLLBACK" })
            .unwrap();
        b.execute("BEGIN").unwrap();
        page_size(
            &b,
            "PRAGMA page_size",
            if materialized { 8192 } else { 4096 },
        );
        query(&b, "SELECT * FROM sqlite_schema");
        page_size(&b, "PRAGMA page_size", if commit { 8192 } else { 4096 });
        b.execute("ROLLBACK").unwrap();
        assert_clean(&b);
    }
}

#[cfg(feature = "test-hooks")]
#[test]
fn sql_page_size_open_unknown_metadata_completion_preserves_original_identity() {
    let db = format_database(
        Arc::new(support::Cluster::new_sql()),
        43,
        JournalPolicy::Rollback,
    );
    let a = db.connect().unwrap();
    a.execute("PRAGMA page_size=8192; CREATE TABLE t(v)")
        .unwrap();
    mako_kv::runtime::drop_next_commit_reply();
    let error = db.connect().err().unwrap();
    let storage = error.storage.unwrap();
    assert_eq!(storage.kind(), mako_kv::ErrorKind::UnknownCommit);
    let original = storage.transaction_id().unwrap();
    assert_eq!(db.resolve(original).unwrap(), mako_kv::Outcome::Commit);
    let b = db.connect().unwrap();
    page_size(&b, "PRAGMA page_size", 8192);
    assert_eq!(db.resolve(original).unwrap(), mako_kv::Outcome::Commit);
    assert_clean(&b);
}
#[test]
fn sql_page_size_prepare_and_reprepare_while_foreign_writer_excludes_readers() {
    let cluster = Arc::new(support::Cluster::new_sql());
    for (id, materialized, commit) in [
        (50, true, true),
        (51, true, false),
        (52, false, true),
        (53, false, false),
    ] {
        let db = format_database(cluster.clone(), id, JournalPolicy::Rollback);
        let a = db.connect().unwrap();
        a.execute("PRAGMA page_size=8192").unwrap();
        if materialized {
            a.execute("CREATE TABLE t(v)").unwrap();
        }
        a.execute("BEGIN EXCLUSIVE").unwrap();
        if !materialized {
            a.execute("CREATE TABLE t(v)").unwrap();
        }
        let b = db.connect().unwrap();
        let initial = if materialized { 8192 } else { 4096 };
        for sql in ["PRAGMA page_size", "PRAGMA main.PAGE_SIZE"] {
            page_size(&b, sql, initial);
        }
        // SQLite uses the connection's requested page size for a new TEMP
        // database. Merely opening an existing main database is not a request.
        page_size(&b, "PRAGMA temp.page_size", 4096);
        b.execute("PRAGMA main.page_size=16384").unwrap();
        let cached = if materialized { 8192 } else { 16384 };
        page_size(&b, "PRAGMA page_size", cached);
        assert!(!query(&b, "EXPLAIN PRAGMA page_size").is_empty());
        let mut getter = b.prepare("PRAGMA main.page_size").unwrap();
        assert!(matches!(getter.step().unwrap(), StepResult::Row));
        assert_eq!(
            getter.row().unwrap().get::<i64>(0).unwrap(),
            i64::from(cached)
        );
        assert!(matches!(getter.step().unwrap(), StepResult::Done));
        getter.reset().unwrap();
        b.set_triggers_enabled(false);
        assert!(matches!(getter.step().unwrap(), StepResult::Row));
        assert_eq!(
            getter.row().unwrap().get::<i64>(0).unwrap(),
            i64::from(cached)
        );
        assert!(matches!(getter.step().unwrap(), StepResult::Done));
        drop(getter);
        assert!(b.execute("SELECT count(*) FROM sqlite_schema").is_err());
        assert!(matches!(
            b.last_storage_error().unwrap().kind(),
            mako_kv::ErrorKind::Busy | mako_kv::ErrorKind::TryAgain
        ));
        assert!(b.get_auto_commit());
        assert_eq!(
            b.get_tx_state(),
            turso_core::connection::TransactionState::None
        );
        a.execute(if commit { "COMMIT" } else { "ROLLBACK" })
            .unwrap();
        page_size(&b, "PRAGMA page_size", cached);
        assert_eq!(
            query(&b, "SELECT count(*) FROM sqlite_schema"),
            vec![vec![json!(if materialized || commit { 1 } else { 0 })]]
        );
        page_size(
            &b,
            "PRAGMA page_size",
            if materialized || commit { 8192 } else { 16384 },
        );
        assert_clean(&a);
        assert_clean(&b);
    }
}
