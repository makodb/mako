use super::*;

const RW: i32 = sqlite::SQLITE_OPEN_READWRITE | sqlite::SQLITE_OPEN_CREATE;

#[test]
fn private_attach_resolves_registration_at_attach_time() {
    // Run in its own process too, with no installed factory at open.
    let db = open(c":memory:", RW);
    execute(db, "CREATE TABLE t(x); INSERT INTO t VALUES(4)");
    let (_, database) = database();
    let registration = register(c"private-attach-late", database).unwrap();
    execute(db, "ATTACH 'private-attach-late' AS aux; CREATE TABLE aux.t(x); INSERT INTO aux.t SELECT x FROM main.t");
    let peer = open(c"private-attach-late", RW);
    drop(registration);
    execute(db, "UPDATE aux.t SET x=x+1");
    assert_eq!(scalar(peer, c"SELECT x FROM t"), 5);
    execute(db, "DETACH aux");
    assert_eq!(
        exec(db, "ATTACH 'private-attach-late' AS aux"),
        sqlite::SQLITE_ERROR
    );
    assert_eq!(scalar(db, c"SELECT x FROM main.t"), 4);
    for handle in [peer, db] {
        assert_eq!(unsafe { sqlite::sqlite3_close(handle) }, sqlite::SQLITE_OK);
    }
}

#[test]
fn private_attach_mixed_transactions_survive_restart() {
    // Native table 1 is on owner 0 and table 2 is on owner 1.
    let backend = two_catalog_backend();
    let first = Database::new(backend.clone(), 1, [31; 16]);
    first.initialize().unwrap();
    let second = Database::new(backend.clone(), 2, [42; 16]);
    second.initialize().unwrap();
    let one = register(c"private-attach-one", first).unwrap();
    let two = register(c"private-attach-two", second).unwrap();
    for (i, name) in [c":memory:", c""].into_iter().enumerate() {
        let db = open(name, RW);
        execute(db,"CREATE TABLE t(x); INSERT INTO t VALUES(3); CREATE TEMP TABLE tmp(x); INSERT INTO tmp VALUES(5); ATTACH 'private-attach-one' AS a; ATTACH 'private-attach-two' AS b");
        if i == 0 {
            execute(db,"CREATE TABLE a.ta(x UNIQUE); CREATE TABLE b.tb(y); INSERT INTO a.ta VALUES(10); INSERT INTO b.tb VALUES(20)");
        }
        execute(db, "BEGIN; UPDATE t SET x=4; UPDATE a.ta SET x=x+1; UPDATE b.tb SET y=y+2; SAVEPOINT s; UPDATE t SET x=6; DELETE FROM a.ta; DELETE FROM b.tb; ROLLBACK TO s; RELEASE s; COMMIT");
        assert_eq!(scalar(db, c"SELECT x FROM main.t"), 4);
        assert_eq!(
            scalar(db, c"SELECT a.ta.x + b.tb.y FROM a.ta, b.tb"),
            33 + i as i64 * 3
        );
        execute(
            db,
            "BEGIN; UPDATE a.ta SET x=1; DROP TABLE b.tb; UPDATE t SET x=9; ROLLBACK",
        );
        assert_eq!(scalar(db, c"SELECT x FROM t"), 4);
        assert_eq!(scalar(db, c"SELECT x FROM tmp"), 5);
        assert_eq!(scalar(db, c"SELECT y FROM b.tb"), 22 + i as i64 * 2);
        assert_eq!(unsafe { sqlite::sqlite3_close(db) }, sqlite::SQLITE_OK);
    }
    drop(one);
    drop(two);
    let backend = reopen_sql_backend(backend);
    for (table, namespace, query, expected) in [
        (1, 31, c"SELECT x FROM ta", 12),
        (2, 42, c"SELECT y FROM tb", 24),
    ] {
        let database = Database::new(backend.clone(), table, [namespace; 16]);
        let _registered = register(c"private-attach-reopen", database).unwrap();
        let db = open(c"private-attach-reopen", RW);
        assert_eq!(scalar(db, query), expected);
        assert_eq!(
            scalar(db, c"SELECT count(*) FROM sqlite_schema WHERE name='t'"),
            0
        );
        assert_eq!(unsafe { sqlite::sqlite3_close(db) }, sqlite::SQLITE_OK);
    }
}

#[test]
fn private_attach_keeps_open_transaction_and_readonly() {
    let (_, database) = database();
    let _registration = register(c"private-attach-access", database).unwrap();
    let db = open(c":memory:", RW);
    execute(db,"CREATE TABLE local(x); INSERT INTO local VALUES(5); BEGIN; SAVEPOINT s; UPDATE local SET x=8; ATTACH 'private-attach-access' AS aux; CREATE TABLE aux.discarded(x); ROLLBACK TO s; RELEASE s; COMMIT");
    assert_eq!(scalar(db, c"SELECT x FROM local"), 5);
    assert_eq!(
        scalar(
            db,
            c"SELECT count(*) FROM aux.sqlite_schema WHERE name='discarded'"
        ),
        0
    );
    execute(db, "CREATE TABLE aux.t(x); INSERT INTO aux.t VALUES(11)");
    assert_eq!(unsafe { sqlite::sqlite3_close(db) }, sqlite::SQLITE_OK);
    let db = open(c":memory:", sqlite::SQLITE_OPEN_READONLY);
    execute(db, "ATTACH 'private-attach-access' AS aux");
    assert_eq!(scalar(db, c"SELECT x FROM aux.t"), 11);
    assert_eq!(exec(db, "UPDATE aux.t SET x=12"), sqlite::SQLITE_READONLY);
    assert_eq!(unsafe { sqlite::sqlite3_close(db) }, sqlite::SQLITE_OK);
}

pub(super) fn unknown_commit(database: Database, lose_reply: impl FnOnce()) {
    let registration = register(c"private-attach-outcome", database).unwrap();
    let db = open(c":memory:", RW);
    execute(db,"ATTACH 'private-attach-outcome' AS aux; CREATE TABLE aux.t(x); INSERT INTO aux.t VALUES(10); BEGIN; UPDATE aux.t SET x=x+1");
    let peer = open(c"private-attach-outcome", RW);
    drop(registration);
    lose_reply();
    assert_eq!(exec(db, "COMMIT"), sqlite::SQLITE_IOERR);
    unsafe {
        let error = mako_sql_capi::storage_error(&*db).unwrap();
        assert_eq!(error.kind(), mako_kv::ErrorKind::UnknownCommit);
        let id = error.transaction_id().unwrap();
        assert_eq!(mako_sql_capi::resolve(&*db, id).unwrap(), Outcome::Commit);
        assert_eq!(exec(db, "SELECT 1"), sqlite::SQLITE_IOERR);
        assert_eq!(exec(db, "UPDATE aux.t SET x=x+1"), sqlite::SQLITE_IOERR);
        let mut diagnostic = std::ptr::null_mut();
        assert_eq!(
            mako_sql_capi::ffi::mako_sql_storage_error(db, &mut diagnostic),
            sqlite::SQLITE_OK
        );
        assert_eq!(scalar(peer, c"SELECT x FROM t"), 11);
        assert_eq!(sqlite::sqlite3_close(peer), sqlite::SQLITE_OK);
        assert_eq!(sqlite::sqlite3_close(db), sqlite::SQLITE_OK);
        let mut resolution_failure = std::ptr::null_mut();
        let mut outcome = 0;
        assert_eq!(
            mako_sql_capi::ffi::mako_sql_error_resolve(
                diagnostic,
                &mut outcome,
                &mut resolution_failure
            ),
            sqlite::SQLITE_OK
        );
        assert_eq!(outcome, 1);
        assert!(resolution_failure.is_null());
        mako_sql_capi::ffi::mako_sql_error_free(diagnostic);
    }
}

#[test]
fn private_attach_rolls_back_schema_created_before_attachment() {
    let (_, database) = database();
    let _registration = register(c"private-attach-schema", database).unwrap();
    let db = open(c":memory:", RW);
    execute(db,"CREATE TABLE original(v); INSERT INTO original VALUES(8); BEGIN; DROP TABLE original; CREATE TABLE transient(x); ATTACH 'private-attach-schema' AS aux; CREATE TABLE aux.other(x); ROLLBACK");
    assert_eq!(
        scalar(
            db,
            c"SELECT count(*) FROM aux.sqlite_schema WHERE name='other'"
        ),
        0
    );
    assert_eq!(scalar(db, c"SELECT v FROM original"), 8);
    assert_eq!(
        exec(db, "INSERT INTO transient VALUES(1)"),
        sqlite::SQLITE_ERROR
    );
    execute(
        db,
        "CREATE TABLE aux.persisted(v); INSERT INTO aux.persisted SELECT v FROM original",
    );
    assert_eq!(scalar(db, c"SELECT v FROM aux.persisted"), 8);
    assert_eq!(unsafe { sqlite::sqlite3_close(db) }, sqlite::SQLITE_OK);
}

#[test]
fn private_attach_statement_keeps_original_registration() {
    let (backend, first) = database();
    let second = Database::new(backend, 1, [43; 16]);
    second.initialize().unwrap();
    let one = register(c"private-attach-rebind", first).unwrap();
    let db = open(c":memory:", RW);
    execute(
        db,
        "ATTACH 'private-attach-rebind' AS a; CREATE TABLE a.t(x); INSERT INTO a.t VALUES(17)",
    );
    drop(one);
    let two = register(c"private-attach-rebind", second).unwrap();
    execute(
        db,
        "ATTACH 'private-attach-rebind' AS b; CREATE TABLE b.t(y); INSERT INTO b.t VALUES(9)",
    );
    let statement = prepare(db, c"SELECT a.t.x + b.t.y FROM a.t, b.t");
    drop(two);
    unsafe {
        assert_eq!(sqlite::sqlite3_close_v2(db), sqlite::SQLITE_OK);
        assert_eq!(sqlite::sqlite3_step(statement), sqlite::SQLITE_ROW);
        assert_eq!(sqlite::sqlite3_column_int(statement, 0), 26);
        assert_eq!(sqlite::sqlite3_finalize(statement), sqlite::SQLITE_OK);
    }
}

const URI: i32 = RW | sqlite::SQLITE_OPEN_URI;

fn check_access(db: *mut sqlite::sqlite3, alias: &CStr, name: &CStr, readonly: i32) {
    unsafe {
        assert_eq!(sqlite::sqlite3_db_readonly(db, alias.as_ptr()), readonly);
        let filename = sqlite::sqlite3_db_filename(db, alias.as_ptr());
        assert!(!filename.is_null());
        assert_eq!(CStr::from_ptr(filename), name);
    }
}

#[test]
fn attach_uri_modes_are_per_catalog() {
    let (backend, first) = database();
    let second = Database::new(backend, 1, [89; 16]);
    second.initialize().unwrap();
    let _first = register(c"uri-first", first).unwrap();
    let _second = register(c"uri-second", second).unwrap();
    let seed = open(c"uri-first", RW);
    execute(seed, "CREATE TABLE t(x); INSERT INTO t VALUES(8)");
    let db = open(c":memory:", URI);
    execute(db, "ATTACH 'file:uri-%66irst?mode=rw&mode=ro#tail' AS a; ATTACH 'file:uri-second?mode=rw' AS b");
    check_access(db, c"A", c"uri-first", 1);
    check_access(db, c"b", c"uri-second", 0);
    execute(
        db,
        "BEGIN IMMEDIATE; CREATE TABLE b.t(x); INSERT INTO b.t SELECT x FROM a.t; COMMIT",
    );
    assert_eq!(exec(db, "UPDATE a.t SET x=42"), sqlite::SQLITE_READONLY);
    assert_eq!(exec(db, "CREATE TABLE a.nope(x)"), sqlite::SQLITE_READONLY);
    execute(db, "UPDATE b.t SET x=x+1");
    assert_eq!(scalar(db, c"SELECT x FROM b.t"), 9);
    assert_eq!(scalar(seed, c"SELECT x FROM t"), 8);
    execute(db, "DETACH a; ATTACH 'uri-first' AS a");
    check_access(db, c"a", c"uri-first", 0);
    execute(db, "UPDATE a.t SET x=3");
    assert_eq!(scalar(seed, c"SELECT x FROM t"), 3);
    for handle in [db, seed] {
        assert_eq!(unsafe { sqlite::sqlite3_close(handle) }, sqlite::SQLITE_OK);
    }
}

#[test]
fn attach_uri_respects_open_flags_and_configured_names() {
    let (backend, main) = database();
    let target = Database::new(backend, 1, [92; 16]);
    target.initialize().unwrap();
    let mut registration = register(c"uri-config", main).unwrap();
    registration
        .configure_attachment("allowed", &target)
        .unwrap();
    let _target = register(c"uri-unlisted", target).unwrap();
    let db = open(c"file:uri-config?mode=ro", URI);
    check_access(db, c"main", c"uri-config", 1);
    assert_eq!(
        exec(db, "ATTACH 'file:uri-unlisted?mode=rw' AS aux"),
        sqlite::SQLITE_ERROR
    );
    execute(db,"ATTACH 'file:%61llowed?mode=rwc' AS aux; CREATE TABLE aux.t(x); INSERT INTO aux.t VALUES(2)");
    check_access(db, c"aux", c"allowed", 0);
    assert_eq!(
        exec(db, "CREATE TABLE main.bad(x)"),
        sqlite::SQLITE_READONLY
    );
    assert_eq!(unsafe { sqlite::sqlite3_close(db) }, sqlite::SQLITE_OK);
    for (flags, mode) in [
        (sqlite::SQLITE_OPEN_READONLY, "rw"),
        (sqlite::SQLITE_OPEN_READWRITE, "rwc"),
    ] {
        let db = open(c"uri-config", flags | sqlite::SQLITE_OPEN_URI);
        assert_eq!(
            exec(db, &format!("ATTACH 'file:allowed?mode={mode}' AS aux")),
            sqlite::SQLITE_ERROR
        );
        execute(db, "ATTACH 'file:allowed?mode=ro' AS aux");
        check_access(db, c"aux", c"allowed", 1);
        assert_eq!(scalar(db, c"SELECT x FROM aux.t"), 2);
        assert_eq!(exec(db, "DELETE FROM aux.t"), sqlite::SQLITE_READONLY);
        assert_eq!(unsafe { sqlite::sqlite3_close(db) }, sqlite::SQLITE_OK);
    }
}

#[test]
fn attach_uri_private_memory_and_invalid_names() {
    let (_, database) = database();
    let _catalog = register(c"uri-shadow", database).unwrap();
    let plain = open(c":memory:", RW);
    assert_eq!(
        exec(plain, "ATTACH 'file:uri-shadow?mode=rw' AS aux"),
        sqlite::SQLITE_ERROR
    );
    assert_eq!(unsafe { sqlite::sqlite3_close(plain) }, sqlite::SQLITE_OK);
    let db = open(c"", URI);
    for path in [
        "file:uri-shadow?mode=bad",
        "file:uri-shadow?cache=bogus",
        "file:uri-shadow?vfs=bad",
        "file://foreign/uri-shadow",
        "file:uri-shadow?mode=ro&mode=rw",
        "file:missing?mode=rwc",
    ] {
        assert_eq!(
            exec(db, &format!("ATTACH '{path}' AS aux")),
            sqlite::SQLITE_ERROR
        );
    }
    execute(db,"ATTACH 'file:uri-shadow?mode=memory&cache=private' AS aux; CREATE TABLE aux.t(x); INSERT INTO aux.t VALUES(11)");
    check_access(db, c"aux", c"", 0);
    execute(db, "ATTACH 'file:uri-shadow?mode=ro' AS real");
    check_access(db, c"real", c"uri-shadow", 1);
    assert_eq!(
        scalar(
            db,
            c"SELECT count(*) FROM real.sqlite_schema WHERE name='t'"
        ),
        0
    );
    assert_eq!(scalar(db, c"SELECT x FROM aux.t"), 11);
    assert_eq!(unsafe { sqlite::sqlite3_close(db) }, sqlite::SQLITE_OK);

    let db = open(
        c":memory:",
        sqlite::SQLITE_OPEN_READONLY | sqlite::SQLITE_OPEN_URI,
    );
    execute(db, "ATTACH 'file:uri-shadow?mode=memory' AS scratch; CREATE TABLE scratch.t(x); INSERT INTO scratch.t VALUES(3)");
    check_access(db, c"scratch", c"", 0);
    execute(db, "ATTACH 'uri-shadow' AS aux");
    check_access(db, c"aux", c"uri-shadow", 1);
    assert_eq!(
        scalar(db, c"SELECT count(*) FROM aux.sqlite_schema WHERE name='t'"),
        0
    );
    assert_eq!(exec(db, "CREATE TABLE aux.bad(x)"), sqlite::SQLITE_READONLY);
    assert_eq!(unsafe { sqlite::sqlite3_close(db) }, sqlite::SQLITE_OK);
}
