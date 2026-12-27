use super::*;

struct Pair {
    source: *mut sqlite::sqlite3,
    destination: *mut sqlite::sqlite3,
    backend: Arc<MemoryBackend>,
    _source_registration: mako_sql_capi::Registration,
    _destination_registration: mako_sql_capi::Registration,
}

impl Pair {
    fn new(readonly: bool) -> Self {
        let backend = Arc::new(MemoryBackend::new([1]));
        let source = Database::new(backend.clone(), 1, [61; 16]);
        let destination = Database::new(backend.clone(), 1, [62; 16]);
        source.initialize().unwrap();
        destination.initialize().unwrap();
        let source_registration = register(c"model-backup-source", source).unwrap();
        let destination_registration = register(c"model-backup-destination", destination).unwrap();
        let source = open(c"model-backup-source", sqlite::SQLITE_OPEN_READWRITE);
        let destination = open(c"model-backup-destination", sqlite::SQLITE_OPEN_READWRITE);
        execute(source, "CREATE TABLE t(v INTEGER UNIQUE,b BLOB); INSERT INTO t(rowid,v,b) VALUES(-7,42,zeroblob(10000)),(1007,9,x'00ff'); CREATE TABLE wr(k TEXT PRIMARY KEY,v) WITHOUT ROWID; INSERT INTO wr VALUES('key',77); PRAGMA user_version=123");
        execute(
            destination,
            "CREATE TABLE old(x); INSERT INTO old VALUES(99); PRAGMA schema_version=99",
        );
        let destination = if readonly {
            assert_eq!(
                unsafe { sqlite::sqlite3_close(destination) },
                sqlite::SQLITE_OK
            );
            open(c"model-backup-destination", sqlite::SQLITE_OPEN_READONLY)
        } else {
            destination
        };
        Self {
            source,
            destination,
            backend,
            _source_registration: source_registration,
            _destination_registration: destination_registration,
        }
    }
}

impl Drop for Pair {
    fn drop(&mut self) {
        unsafe {
            assert_eq!(sqlite::sqlite3_close_v2(self.source), sqlite::SQLITE_OK);
            assert_eq!(
                sqlite::sqlite3_close_v2(self.destination),
                sqlite::SQLITE_OK
            );
        }
    }
}

#[test]
fn backup_temp_source_copies_raw_tables_indexes_and_schema() {
    let pair = Pair::new(false);
    execute(pair.source, "CREATE TEMP TABLE copied(v INTEGER UNIQUE,b BLOB); INSERT INTO temp.copied(rowid,v,b) VALUES(-7,42,zeroblob(20000)),(1007,9,x'00ff'); CREATE TEMP TABLE primary_rows(k TEXT PRIMARY KEY,v) WITHOUT ROWID; INSERT INTO temp.primary_rows VALUES('key',77); CREATE TEMP TABLE dense(v); WITH RECURSIVE n(x) AS(VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<2000) INSERT INTO temp.dense SELECT x FROM n; PRAGMA temp.user_version=321");
    let pages = scalar(pair.source, c"PRAGMA temp.page_count");
    let backup = BackupHandle(unsafe {
        sqlite::sqlite3_backup_init(
            pair.destination,
            c"main".as_ptr(),
            pair.source,
            c"temp".as_ptr(),
        )
    });
    assert!(!backup.0.is_null());
    assert_eq!(backup.step(2), sqlite::SQLITE_OK);
    assert_eq!(backup.counters(), (pages - 2, pages));
    assert_eq!(backup.step(1), sqlite::SQLITE_OK);
    assert_eq!(backup.counters(), (pages - 3, pages));
    assert_eq!(backup.step(-1), sqlite::SQLITE_DONE);
    assert_eq!(backup.finish(), sqlite::SQLITE_OK);
    assert_eq!(scalar(pair.destination, c"SELECT sum(v) FROM copied"), 51);
    assert_eq!(
        scalar(pair.destination, c"SELECT rowid FROM copied WHERE v=42"),
        -7
    );
    assert_eq!(
        scalar(pair.destination, c"SELECT length(b) FROM copied WHERE v=42"),
        20000
    );
    assert_eq!(scalar(pair.destination, c"SELECT v FROM primary_rows"), 77);
    assert_eq!(
        scalar(pair.destination, c"SELECT count(*) FROM dense"),
        2000
    );
    assert_eq!(scalar(pair.destination, c"PRAGMA user_version"), 321);
    assert_eq!(scalar(pair.source, c"SELECT sum(v) FROM main.t"), 51);
}

#[test]
fn backup_temp_source_handles_compact_rowid_records() {
    let pair = Pair::new(false);
    execute(pair.source, "CREATE TEMP TABLE compact(v); WITH RECURSIVE n(x) AS(VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<4000) INSERT INTO temp.compact SELECT 0 FROM n");
    let backup = BackupHandle(unsafe {
        sqlite::sqlite3_backup_init(
            pair.destination,
            c"main".as_ptr(),
            pair.source,
            c"temp".as_ptr(),
        )
    });
    assert!(!backup.0.is_null());
    assert_eq!(backup.step(-1), sqlite::SQLITE_DONE);
    assert_eq!(backup.finish(), sqlite::SQLITE_OK);
    assert_eq!(
        scalar(pair.destination, c"SELECT count(*) FROM compact"),
        4000
    );
}

#[test]
fn backup_temp_source_rejects_private_writes_and_restarts_after_commit() {
    let pair = Pair::new(false);
    execute(pair.source, "CREATE TEMP TABLE copied(v,b); INSERT INTO temp.copied VALUES(7,zeroblob(20000)); BEGIN; UPDATE temp.copied SET v=8");
    let backup = BackupHandle(unsafe {
        sqlite::sqlite3_backup_init(
            pair.destination,
            c"main".as_ptr(),
            pair.source,
            c"temp".as_ptr(),
        )
    });
    assert!(!backup.0.is_null());
    assert_eq!(backup.step(2), sqlite::SQLITE_BUSY);
    execute(pair.source, "COMMIT");
    let pages = scalar(pair.source, c"PRAGMA temp.page_count");
    assert_eq!(backup.step(2), sqlite::SQLITE_OK);
    let owner = pair.backend.active_writers();
    execute(pair.source, "BEGIN; UPDATE temp.copied SET v=9");
    assert_eq!(backup.step(1), sqlite::SQLITE_BUSY);
    assert_eq!(pair.backend.active_writers(), owner);
    execute(pair.source, "COMMIT");
    assert_eq!(backup.step(1), sqlite::SQLITE_OK);
    assert_eq!(backup.counters(), (pages - 1, pages));
    assert_eq!(backup.step(-1), sqlite::SQLITE_DONE);
    assert_eq!(backup.finish(), sqlite::SQLITE_OK);
    assert_eq!(scalar(pair.destination, c"SELECT v FROM copied"), 9);
}

#[test]
fn backup_temp_source_cancellation_and_empty_source_preserve_connection_state() {
    for empty in [false, true] {
        let pair = Pair::new(false);
        if !empty {
            execute(
                pair.source,
                "CREATE TEMP TABLE copied(v,b); INSERT INTO temp.copied VALUES(7,zeroblob(20000))",
            );
        }
        let backup = BackupHandle(unsafe {
            sqlite::sqlite3_backup_init(
                pair.destination,
                c"main".as_ptr(),
                pair.source,
                c"temp".as_ptr(),
            )
        });
        assert!(!backup.0.is_null());
        assert_eq!(
            backup.step(if empty { 0 } else { 1 }),
            if empty {
                sqlite::SQLITE_DONE
            } else {
                sqlite::SQLITE_OK
            }
        );
        assert_eq!(backup.finish(), sqlite::SQLITE_OK);
        if empty {
            assert_eq!(
                scalar(pair.destination, c"SELECT count(*) FROM sqlite_schema"),
                0
            );
        } else {
            assert_eq!(scalar(pair.destination, c"SELECT x FROM old"), 99);
        }
        execute(
            pair.source,
            "CREATE TEMP TABLE later(x); INSERT INTO temp.later VALUES(7)",
        );
        assert_eq!(scalar(pair.source, c"SELECT sum(v) FROM main.t"), 51);
    }
}

#[test]
fn backup_temp_source_never_calls_application_collations() {
    unsafe extern "C" fn compare(
        context: *mut std::ffi::c_void,
        na: i32,
        a: *const std::ffi::c_void,
        nb: i32,
        b: *const std::ffi::c_void,
    ) -> i32 {
        let calls = unsafe { &mut *context.cast::<usize>() };
        *calls += 1;
        let a = unsafe { std::slice::from_raw_parts(a.cast::<u8>(), na as usize) };
        let b = unsafe { std::slice::from_raw_parts(b.cast::<u8>(), nb as usize) };
        b.cmp(a) as i32
    }
    for destination_name in [c"main", c"temp"] {
        let pair = Pair::new(false);
        let mut calls = 0usize;
        assert_eq!(
            unsafe {
                sqlite::sqlite3_create_collation_v2(
                    pair.source,
                    c"reverse".as_ptr(),
                    1,
                    (&mut calls as *mut usize).cast(),
                    Some(compare),
                    None,
                )
            },
            sqlite::SQLITE_OK
        );
        execute(pair.source, "CREATE TEMP TABLE copied(v TEXT); CREATE INDEX temp.by_v ON copied(v COLLATE reverse); WITH RECURSIVE n(x) AS(VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<512) INSERT INTO temp.copied SELECT printf('%05d',x) FROM n");
        calls = 0;
        let backup = BackupHandle(unsafe {
            sqlite::sqlite3_backup_init(
                pair.destination,
                destination_name.as_ptr(),
                pair.source,
                c"temp".as_ptr(),
            )
        });
        assert!(!backup.0.is_null());
        assert_eq!(backup.step(1), sqlite::SQLITE_OK);
        assert_eq!(backup.step(-1), sqlite::SQLITE_DONE);
        assert_eq!(backup.finish(), sqlite::SQLITE_OK);
        assert_eq!(calls, 0);
        assert_eq!(
            unsafe {
                sqlite::sqlite3_create_collation_v2(
                    pair.destination,
                    c"reverse".as_ptr(),
                    1,
                    (&mut calls as *mut usize).cast(),
                    Some(compare),
                    None,
                )
            },
            sqlite::SQLITE_OK
        );
        assert_eq!(scalar(pair.destination, c"SELECT cast(v AS INTEGER) FROM copied INDEXED BY by_v ORDER BY v COLLATE reverse LIMIT 1"), 512);
    }
}

#[test]
fn backup_temp_destination_replaces_only_temp_and_refreshes_schema() {
    let pair = Pair::new(false);
    execute(pair.destination, "CREATE TEMP TABLE previous(x); INSERT INTO temp.previous VALUES(7); PRAGMA temp.schema_version=99");
    let old = prepare(pair.destination, c"SELECT x FROM temp.previous");
    let backup = BackupHandle(unsafe {
        sqlite::sqlite3_backup_init(
            pair.destination,
            c"temp".as_ptr(),
            pair.source,
            c"main".as_ptr(),
        )
    });
    assert!(!backup.0.is_null());
    assert_eq!(backup.step(1), sqlite::SQLITE_OK);
    assert_eq!(backup.step(-1), sqlite::SQLITE_DONE);
    assert_eq!(backup.finish(), sqlite::SQLITE_OK);
    assert_eq!(unsafe { sqlite::sqlite3_step(old) }, sqlite::SQLITE_ERROR);
    assert_eq!(
        unsafe { sqlite::sqlite3_finalize(old) },
        sqlite::SQLITE_ERROR
    );
    assert_eq!(scalar(pair.destination, c"SELECT sum(v) FROM temp.t"), 51);
    assert_eq!(
        scalar(pair.destination, c"SELECT rowid FROM temp.t WHERE v=42"),
        -7
    );
    assert_eq!(
        scalar(pair.destination, c"SELECT length(b) FROM temp.t WHERE v=42"),
        10000
    );
    assert_eq!(scalar(pair.destination, c"SELECT v FROM temp.wr"), 77);
    assert_eq!(scalar(pair.destination, c"PRAGMA temp.user_version"), 123);
    assert_eq!(scalar(pair.destination, c"PRAGMA temp.schema_version"), 100);
    assert_eq!(scalar(pair.destination, c"SELECT x FROM main.old"), 99);
    execute(
        pair.destination,
        "BEGIN; UPDATE temp.t SET v=43 WHERE rowid=-7; ROLLBACK",
    );
    assert_eq!(scalar(pair.destination, c"SELECT sum(v) FROM temp.t"), 51);
    execute(
        pair.destination,
        "BEGIN; CREATE TEMP TABLE newer(x); ROLLBACK",
    );
    assert_eq!(scalar(pair.destination, c"SELECT sum(v) FROM temp.t"), 51);
}

#[test]
fn backup_temp_destination_cancellation_and_source_change() {
    let pair = Pair::new(false);
    execute(
        pair.destination,
        "CREATE TEMP TABLE previous(x,b); INSERT INTO temp.previous VALUES(7,zeroblob(80000))",
    );
    let start = || {
        BackupHandle(unsafe {
            sqlite::sqlite3_backup_init(
                pair.destination,
                c"temp".as_ptr(),
                pair.source,
                c"main".as_ptr(),
            )
        })
    };
    let backup = start();
    assert!(!backup.0.is_null());
    assert_eq!(backup.step(1), sqlite::SQLITE_OK);
    assert_eq!(backup.finish(), sqlite::SQLITE_OK);
    assert_eq!(
        scalar(pair.destination, c"SELECT length(b) FROM temp.previous"),
        80000
    );
    execute(
        pair.destination,
        "INSERT INTO temp.previous VALUES(8,x'00')",
    );
    let backup = start();
    assert_eq!(backup.step(1), sqlite::SQLITE_OK);
    execute(pair.source, "UPDATE t SET v=43 WHERE rowid=-7");
    assert_eq!(backup.step(-1), sqlite::SQLITE_DONE);
    assert_eq!(backup.finish(), sqlite::SQLITE_OK);
    assert_eq!(scalar(pair.destination, c"SELECT sum(v) FROM temp.t"), 52);
    // Reuse page numbers beyond the smaller replacement's end.
    execute(
        pair.destination,
        "CREATE TEMP TABLE later(x); INSERT INTO temp.later VALUES(zeroblob(160000))",
    );
    assert_eq!(
        scalar(pair.destination, c"SELECT length(x) FROM temp.later"),
        160000
    );
}

#[test]
fn backup_temp_destination_empty_source_and_readonly_main() {
    let pair = Pair::new(true);
    execute(
        pair.destination,
        "CREATE TEMP TABLE previous(x); INSERT INTO temp.previous VALUES(7)",
    );
    let backup = BackupHandle(unsafe {
        sqlite::sqlite3_backup_init(
            pair.destination,
            c"temp".as_ptr(),
            pair.source,
            c"temp".as_ptr(),
        )
    });
    assert!(!backup.0.is_null());
    assert_eq!(backup.step(0), sqlite::SQLITE_DONE);
    assert_eq!(backup.finish(), sqlite::SQLITE_OK);
    assert_eq!(
        scalar(pair.destination, c"SELECT count(*) FROM temp.sqlite_schema"),
        0
    );
    assert_eq!(scalar(pair.destination, c"SELECT x FROM main.old"), 99);
    execute(
        pair.destination,
        "CREATE TEMP TABLE later(x); INSERT INTO temp.later VALUES(8)",
    );
    assert_eq!(scalar(pair.destination, c"SELECT x FROM temp.later"), 8);
}

#[test]
fn backup_temp_destination_refuses_active_transactions_and_page_size_mismatch() {
    let pair = Pair::new(false);
    execute(pair.destination, "PRAGMA temp.page_size=8192; CREATE TEMP TABLE previous(x); INSERT INTO temp.previous VALUES(7)");
    for statement in [
        "BEGIN; SELECT * FROM temp.previous",
        "BEGIN; UPDATE temp.previous SET x=8",
    ] {
        execute(pair.destination, statement);
        let backup = unsafe {
            sqlite::sqlite3_backup_init(
                pair.destination,
                c"temp".as_ptr(),
                pair.source,
                c"main".as_ptr(),
            )
        };
        assert!(backup.is_null());
        assert_eq!(
            unsafe { sqlite::sqlite3_errcode(pair.destination) },
            sqlite::SQLITE_ERROR
        );
        execute(pair.destination, "ROLLBACK");
    }
    let backup = BackupHandle(unsafe {
        sqlite::sqlite3_backup_init(
            pair.destination,
            c"temp".as_ptr(),
            pair.source,
            c"main".as_ptr(),
        )
    });
    assert!(!backup.0.is_null());
    assert_eq!(backup.step(-1), sqlite::SQLITE_READONLY);
    assert_eq!(backup.finish(), sqlite::SQLITE_READONLY);
    assert_eq!(scalar(pair.destination, c"SELECT x FROM temp.previous"), 7);
    execute(pair.destination, "UPDATE temp.previous SET x=9");
}

#[test]
fn backup_finish_without_step_preserves_destination_and_releases_source() {
    let pair = Pair::new(false);
    unsafe {
        let backup = sqlite::sqlite3_backup_init(
            pair.destination,
            c"main".as_ptr(),
            pair.source,
            c"main".as_ptr(),
        );
        assert!(!backup.is_null());
        assert_eq!(sqlite::sqlite3_backup_remaining(backup), 0);
        assert_eq!(sqlite::sqlite3_backup_pagecount(backup), 0);
        assert_eq!(sqlite::sqlite3_close(pair.source), sqlite::SQLITE_BUSY);
        assert_eq!(sqlite::sqlite3_backup_finish(backup), sqlite::SQLITE_OK);
        assert_eq!(
            sqlite::sqlite3_backup_finish(std::ptr::null_mut()),
            sqlite::SQLITE_OK
        );
    }
    assert_eq!(scalar(pair.destination, c"SELECT x FROM old"), 99);
    assert_eq!(scalar(pair.source, c"SELECT sum(v) FROM t"), 51);
}

#[test]
fn backup_all_copies_records_metadata_and_expires_old_statements() {
    let pair = Pair::new(false);
    let pages = scalar(pair.source, c"PRAGMA page_count");
    let old = prepare(pair.destination, c"SELECT x FROM old");
    let changes = unsafe { sqlite::sqlite3_total_changes64(pair.destination) };
    unsafe {
        let backup = sqlite::sqlite3_backup_init(
            pair.destination,
            c"main".as_ptr(),
            pair.source,
            c"main".as_ptr(),
        );
        assert!(!backup.is_null());
        assert_eq!(sqlite::sqlite3_backup_step(backup, -1), sqlite::SQLITE_DONE);
        assert_eq!(sqlite::sqlite3_backup_remaining(backup), 0);
        assert_eq!(i64::from(sqlite::sqlite3_backup_pagecount(backup)), pages);
        assert_eq!(sqlite::sqlite3_backup_step(backup, -1), sqlite::SQLITE_DONE);
        assert_eq!(sqlite::sqlite3_close(pair.source), sqlite::SQLITE_BUSY);
        assert_eq!(sqlite::sqlite3_backup_finish(backup), sqlite::SQLITE_OK);
        assert_eq!(sqlite::sqlite3_total_changes64(pair.destination), changes);
        assert_eq!(sqlite::sqlite3_step(old), sqlite::SQLITE_ERROR);
        assert_eq!(sqlite::sqlite3_finalize(old), sqlite::SQLITE_ERROR);
    }
    assert_eq!(scalar(pair.destination, c"SELECT sum(v) FROM t"), 51);
    assert_eq!(
        scalar(pair.destination, c"SELECT length(b) FROM t WHERE rowid=-7"),
        10000
    );
    assert_eq!(
        scalar(pair.destination, c"SELECT v FROM wr WHERE k='key'"),
        77
    );
    assert_eq!(scalar(pair.destination, c"PRAGMA user_version"), 123);
    assert_eq!(scalar(pair.destination, c"PRAGMA schema_version"), 100);
    assert_eq!(
        scalar(
            pair.destination,
            c"SELECT count(*) FROM sqlite_schema WHERE name='old'"
        ),
        0
    );
}

#[test]
fn backup_zero_step_and_finish_leave_old_data() {
    let pair = Pair::new(false);
    let pages = scalar(pair.source, c"PRAGMA page_count");
    unsafe {
        let backup = sqlite::sqlite3_backup_init(
            pair.destination,
            c"main".as_ptr(),
            pair.source,
            c"main".as_ptr(),
        );
        assert!(!backup.is_null());
        assert_eq!(sqlite::sqlite3_backup_step(backup, 0), sqlite::SQLITE_OK);
        assert_eq!(i64::from(sqlite::sqlite3_backup_remaining(backup)), pages);
        assert_eq!(i64::from(sqlite::sqlite3_backup_pagecount(backup)), pages);
        assert_eq!(sqlite::sqlite3_backup_finish(backup), sqlite::SQLITE_OK);
    }
    assert_eq!(scalar(pair.destination, c"SELECT x FROM old"), 99);
    execute(pair.destination, "INSERT INTO old VALUES(7)");
}

#[test]
fn backup_source_writer_busy_can_be_retried_or_finished() {
    for retry in [false, true] {
        let pair = Pair::new(false);
        execute(pair.source, "BEGIN IMMEDIATE; INSERT INTO t(v) VALUES(5)");
        unsafe {
            let backup = sqlite::sqlite3_backup_init(
                pair.destination,
                c"main".as_ptr(),
                pair.source,
                c"main".as_ptr(),
            );
            assert!(!backup.is_null());
            assert_eq!(sqlite::sqlite3_backup_step(backup, -1), sqlite::SQLITE_BUSY);
            assert_eq!(sqlite::sqlite3_backup_pagecount(backup), 0);
            assert_eq!(sqlite::sqlite3_errcode(pair.destination), sqlite::SQLITE_OK);
            if retry {
                execute(pair.source, "ROLLBACK");
                assert_eq!(sqlite::sqlite3_backup_step(backup, -1), sqlite::SQLITE_DONE);
            }
            assert_eq!(
                sqlite::sqlite3_backup_finish(backup),
                if retry {
                    sqlite::SQLITE_OK
                } else {
                    sqlite::SQLITE_BUSY
                }
            );
        }
        if retry {
            assert_eq!(scalar(pair.destination, c"SELECT sum(v) FROM t"), 51);
        } else {
            assert_eq!(scalar(pair.destination, c"SELECT x FROM old"), 99);
        }
    }
}

#[test]
fn backup_retains_source_after_close_v2() {
    let mut pair = Pair::new(false);
    unsafe {
        let backup = sqlite::sqlite3_backup_init(
            pair.destination,
            c"main".as_ptr(),
            pair.source,
            c"main".as_ptr(),
        );
        assert!(!backup.is_null());
        assert_eq!(sqlite::sqlite3_close_v2(pair.source), sqlite::SQLITE_OK);
        pair.source = std::ptr::null_mut();
        assert_eq!(sqlite::sqlite3_backup_step(backup, -1), sqlite::SQLITE_DONE);
        assert_eq!(sqlite::sqlite3_backup_finish(backup), sqlite::SQLITE_OK);
    }
    assert_eq!(scalar(pair.destination, c"SELECT sum(v) FROM t"), 51);
}

#[test]
fn backup_readonly_destination_fails_without_replacing_data() {
    let pair = Pair::new(true);
    unsafe {
        let backup = sqlite::sqlite3_backup_init(
            pair.destination,
            c"main".as_ptr(),
            pair.source,
            c"main".as_ptr(),
        );
        assert!(!backup.is_null());
        assert_eq!(
            sqlite::sqlite3_backup_step(backup, -1),
            sqlite::SQLITE_READONLY
        );
        assert_eq!(
            sqlite::sqlite3_backup_step(backup, -1),
            sqlite::SQLITE_READONLY
        );
        assert_eq!(
            sqlite::sqlite3_backup_finish(backup),
            sqlite::SQLITE_READONLY
        );
    }
    assert_eq!(scalar(pair.destination, c"SELECT x FROM old"), 99);
}

#[test]
fn backup_lost_commit_reply_stays_owned_and_is_not_replayed() {
    let pair = Pair::new(false);
    unsafe {
        let backup = sqlite::sqlite3_backup_init(
            pair.destination,
            c"main".as_ptr(),
            pair.source,
            c"main".as_ptr(),
        );
        assert!(!backup.is_null());
        pair.backend.lose_next_commit_reply();
        assert_eq!(
            sqlite::sqlite3_backup_step(backup, -1),
            sqlite::SQLITE_IOERR
        );
        let error = mako_sql_capi::storage_error(&*pair.destination).unwrap();
        assert_eq!(error.kind(), ErrorKind::UnknownCommit);
        let id = error.transaction_id().unwrap();
        assert_eq!(
            mako_sql_capi::resolve(&*pair.destination, id).unwrap(),
            Outcome::Commit
        );
        assert_eq!(
            sqlite::sqlite3_backup_step(backup, -1),
            sqlite::SQLITE_IOERR
        );
        assert_eq!(sqlite::sqlite3_backup_finish(backup), sqlite::SQLITE_IOERR);
        assert_eq!(
            mako_sql_capi::storage_error(&*pair.destination)
                .unwrap()
                .transaction_id(),
            Some(id)
        );
    }
    assert_eq!(exec(pair.destination, "SELECT 1"), sqlite::SQLITE_IOERR);
    let fresh = open(c"model-backup-destination", sqlite::SQLITE_OPEN_READWRITE);
    assert_eq!(scalar(fresh, c"SELECT sum(v) FROM t"), 51);
    assert_eq!(unsafe { sqlite::sqlite3_close(fresh) }, sqlite::SQLITE_OK);
}

#[test]
fn backup_init_reports_names_same_connection_and_destination_transactions() {
    for mode in ["same", "source-name", "destination-name", "read", "write"] {
        let pair = Pair::new(false);
        if mode == "read" {
            execute(pair.destination, "BEGIN; SELECT * FROM old");
        }
        if mode == "write" {
            execute(pair.destination, "BEGIN IMMEDIATE");
        }
        unsafe {
            let backup = sqlite::sqlite3_backup_init(
                pair.destination,
                if mode == "destination-name" {
                    c"absent"
                } else {
                    c"main"
                }
                .as_ptr(),
                if mode == "same" {
                    pair.destination
                } else {
                    pair.source
                },
                if mode == "source-name" {
                    c"absent"
                } else {
                    c"main"
                }
                .as_ptr(),
            );
            assert!(backup.is_null(), "{mode}");
            assert_eq!(
                sqlite::sqlite3_errcode(pair.destination),
                sqlite::SQLITE_ERROR
            );
            let message = CStr::from_ptr(sqlite::sqlite3_errmsg(pair.destination))
                .to_str()
                .unwrap();
            assert_eq!(
                message,
                match mode {
                    "same" => "source and destination must be distinct",
                    "source-name" | "destination-name" => "unknown database absent",
                    _ => "destination database is in use",
                }
            );
        }
    }
}

#[test]
fn backup_preserves_old_error_until_finish_and_allows_an_empty_begin() {
    let pair = Pair::new(false);
    execute(pair.destination, "BEGIN");
    assert_eq!(
        exec(pair.destination, "SELECT missing"),
        sqlite::SQLITE_ERROR
    );
    let previous = unsafe { CStr::from_ptr(sqlite::sqlite3_errmsg(pair.destination)).to_owned() };
    unsafe {
        let backup = sqlite::sqlite3_backup_init(
            pair.destination,
            c"main".as_ptr(),
            pair.source,
            c"main".as_ptr(),
        );
        assert!(!backup.is_null());
        assert_eq!(
            CStr::from_ptr(sqlite::sqlite3_errmsg(pair.destination)),
            previous.as_c_str()
        );
        assert_eq!(sqlite::sqlite3_backup_step(backup, -1), sqlite::SQLITE_DONE);
        assert_eq!(
            sqlite::sqlite3_errcode(pair.destination),
            sqlite::SQLITE_ERROR
        );
        assert_eq!(
            CStr::from_ptr(sqlite::sqlite3_errmsg(pair.destination)),
            previous.as_c_str()
        );
        assert_eq!(sqlite::sqlite3_backup_finish(backup), sqlite::SQLITE_OK);
        assert_eq!(sqlite::sqlite3_errcode(pair.destination), sqlite::SQLITE_OK);
        assert_eq!(sqlite::sqlite3_get_autocommit(pair.destination), 0);
    }
    execute(pair.destination, "ROLLBACK");
    assert_eq!(scalar(pair.destination, c"SELECT sum(v) FROM t"), 51);
}

#[test]
fn backup_preserves_an_existing_source_reader() {
    let pair = Pair::new(false);
    execute(pair.source, "BEGIN");
    assert_eq!(scalar(pair.source, c"SELECT sum(v) FROM t"), 51);
    let writer = open(c"model-backup-source", sqlite::SQLITE_OPEN_READWRITE);
    execute(writer, "INSERT INTO t(v) VALUES(7)");
    unsafe {
        let backup = sqlite::sqlite3_backup_init(
            pair.destination,
            c"main".as_ptr(),
            pair.source,
            c"main".as_ptr(),
        );
        assert!(!backup.is_null());
        assert_eq!(sqlite::sqlite3_backup_step(backup, -1), sqlite::SQLITE_DONE);
        assert_eq!(sqlite::sqlite3_backup_finish(backup), sqlite::SQLITE_OK);
    }
    assert_eq!(scalar(pair.destination, c"SELECT sum(v) FROM t"), 51);
    assert_eq!(scalar(pair.source, c"SELECT sum(v) FROM t"), 51);
    execute(pair.source, "COMMIT");
    assert_eq!(scalar(pair.source, c"SELECT sum(v) FROM t"), 58);
    assert_eq!(unsafe { sqlite::sqlite3_close(writer) }, sqlite::SQLITE_OK);
}

struct BackupHandle(*mut sqlite::sqlite3_backup);
impl BackupHandle {
    fn new(pair: &Pair) -> Self {
        let handle = unsafe {
            sqlite::sqlite3_backup_init(
                pair.destination,
                c"main".as_ptr(),
                pair.source,
                c"main".as_ptr(),
            )
        };
        assert!(!handle.is_null());
        Self(handle)
    }
    fn step(&self, pages: i32) -> i32 {
        unsafe { sqlite::sqlite3_backup_step(self.0, pages) }
    }
    fn counters(&self) -> (i64, i64) {
        unsafe {
            (
                i64::from(sqlite::sqlite3_backup_remaining(self.0)),
                i64::from(sqlite::sqlite3_backup_pagecount(self.0)),
            )
        }
    }
    fn complete_after_model_conflict(&self, destination: *mut sqlite::sqlite3) {
        // The model validates writes against one store-wide version. Source
        // commits make a retained destination candidate conservatively stale.
        // Native cases qualify independent catalog commits without this retry.
        assert_eq!(self.step(-1), sqlite::SQLITE_BUSY);
        assert_eq!(scalar(destination, c"SELECT x FROM old"), 99);
        assert_eq!(self.step(-1), sqlite::SQLITE_DONE);
    }
    fn finish(mut self) -> i32 {
        let handle = std::mem::replace(&mut self.0, std::ptr::null_mut());
        unsafe { sqlite::sqlite3_backup_finish(handle) }
    }
}
impl Drop for BackupHandle {
    fn drop(&mut self) {
        unsafe {
            sqlite::sqlite3_backup_finish(self.0);
        }
    }
}

#[test]
fn backup_bounded_steps_release_source_and_publish_only_at_completion() {
    let pair = Pair::new(false);
    let pages = scalar(pair.source, c"PRAGMA page_count");
    assert!(pages > 2);
    let observer = open(c"model-backup-destination", sqlite::SQLITE_OPEN_READONLY);
    let backup = BackupHandle::new(&pair);
    for copied in 1..=pages {
        let expected = if copied == pages {
            sqlite::SQLITE_DONE
        } else {
            sqlite::SQLITE_OK
        };
        assert_eq!(backup.step(1), expected, "step {copied} of {pages}");
        assert_eq!(backup.counters(), (pages - copied, pages));
        if copied != pages {
            assert_eq!(scalar(observer, c"SELECT x FROM old"), 99);
            assert_eq!(backup.step(0), sqlite::SQLITE_OK);
            assert_eq!(backup.counters(), (pages - copied, pages));
        }
    }
    assert_eq!(backup.finish(), sqlite::SQLITE_OK);
    assert_eq!(scalar(observer, c"SELECT sum(v) FROM t"), 51);
    assert_eq!(
        scalar(pair.destination, c"SELECT length(b) FROM t WHERE rowid=-7"),
        10000
    );
    assert_eq!(
        scalar(pair.destination, c"SELECT v FROM wr WHERE k='key'"),
        77
    );
    assert_eq!(scalar(pair.destination, c"PRAGMA schema_version"), 100);
    assert_eq!(
        unsafe { sqlite::sqlite3_close(observer) },
        sqlite::SQLITE_OK
    );
}

#[test]
fn backup_bounded_cancellation_restores_all_earlier_batches() {
    let pair = Pair::new(false);
    let backup = BackupHandle::new(&pair);
    assert_eq!(backup.step(1), sqlite::SQLITE_OK);
    assert_eq!(backup.step(1), sqlite::SQLITE_OK);
    assert_eq!(backup.finish(), sqlite::SQLITE_OK);
    assert_eq!(scalar(pair.destination, c"SELECT x FROM old"), 99);
    assert_eq!(scalar(pair.destination, c"PRAGMA schema_version"), 99);
    execute(pair.destination, "INSERT INTO old VALUES(7)");
    assert_eq!(scalar(pair.destination, c"SELECT sum(x) FROM old"), 106);
}

#[test]
fn backup_bounded_external_same_size_update_restarts_from_the_new_image() {
    let pair = Pair::new(false);
    let pages = scalar(pair.source, c"PRAGMA page_count");
    let backup = BackupHandle::new(&pair);
    assert_eq!(backup.step(2), sqlite::SQLITE_OK);
    assert_eq!(backup.counters(), (pages - 2, pages));
    let writer = open(c"model-backup-source", sqlite::SQLITE_OPEN_READWRITE);
    execute(writer, "UPDATE t SET v=43 WHERE rowid=-7");
    assert_eq!(scalar(writer, c"PRAGMA page_count"), pages);
    assert_eq!(backup.counters(), (pages - 2, pages));
    assert_eq!(backup.step(1), sqlite::SQLITE_OK);
    assert_eq!(backup.counters(), (pages - 1, pages));
    backup.complete_after_model_conflict(pair.destination);
    assert_eq!(backup.finish(), sqlite::SQLITE_OK);
    assert_eq!(scalar(pair.destination, c"SELECT sum(v) FROM t"), 52);
    assert_eq!(
        scalar(
            pair.destination,
            c"SELECT count(*) FROM t INDEXED BY sqlite_autoindex_t_1 WHERE v=43"
        ),
        1
    );
    assert_eq!(unsafe { sqlite::sqlite3_close(writer) }, sqlite::SQLITE_OK);
}

#[test]
fn backup_retained_source_preserves_progress_across_transaction_completion() {
    for mode in [
        "read-commit",
        "read-rollback",
        "local-commit",
        "start-retained",
        "start-retained-write",
        "foreign-retained",
        "read-close",
        "successor",
    ] {
        let pair = Pair::new(false);
        let pages = scalar(pair.source, c"PRAGMA page_count");
        execute(pair.source, "BEGIN");
        if mode == "start-retained-write" {
            execute(pair.source, "UPDATE t SET v=43 WHERE rowid=-7");
        }
        let reader = prepare(pair.source, c"SELECT v FROM t ORDER BY rowid");
        assert_eq!(unsafe { sqlite::sqlite3_step(reader) }, sqlite::SQLITE_ROW);
        if mode.starts_with("start-retained") {
            execute(pair.source, "COMMIT");
        }
        let backup = BackupHandle::new(&pair);
        assert_eq!(backup.step(2), sqlite::SQLITE_OK);
        if mode == "read-rollback" {
            execute(pair.source, "ROLLBACK");
        } else if !mode.starts_with("start-retained") {
            if mode == "local-commit" {
                execute(pair.source, "UPDATE t SET v=43 WHERE rowid=-7");
            }
            execute(pair.source, "COMMIT");
        }
        if mode == "successor" {
            execute(pair.source, "UPDATE t SET v=43 WHERE rowid=-7");
        }
        if mode == "foreign-retained" {
            let other = open(c"model-backup-source", sqlite::SQLITE_OPEN_READWRITE);
            execute(other, "UPDATE t SET v=43 WHERE rowid=-7");
            assert_eq!(unsafe { sqlite::sqlite3_close(other) }, sqlite::SQLITE_OK);
        }
        let close_early = mode == "read-close" || mode.starts_with("start-retained");
        if close_early {
            assert_eq!(
                unsafe { sqlite::sqlite3_finalize(reader) },
                sqlite::SQLITE_OK
            );
        }
        assert_eq!(backup.step(1), sqlite::SQLITE_OK, "{mode}");
        assert_eq!(backup.counters(), (pages - 3, pages), "{mode}");
        // Completion is unnecessary here: source writes deliberately stale the
        // model's destination attempt. Verify the held source image before
        // cancellation, and leave native tests to qualify independent commits.
        let expected = if matches!(mode, "local-commit" | "start-retained-write" | "successor") {
            52
        } else {
            51
        };
        assert_eq!(
            scalar(pair.source, c"SELECT sum(v) FROM t"),
            expected,
            "{mode}"
        );
        assert_eq!(backup.finish(), sqlite::SQLITE_OK);
        assert_eq!(scalar(pair.destination, c"SELECT x FROM old"), 99);
        if !close_early {
            assert_eq!(
                unsafe { sqlite::sqlite3_finalize(reader) },
                sqlite::SQLITE_OK
            );
        }
    }
}

#[test]
fn backup_retained_source_restarts_only_after_releasing_its_old_image() {
    let pair = Pair::new(false);
    let pages = scalar(pair.source, c"PRAGMA page_count");
    execute(pair.source, "BEGIN");
    let reader = prepare(pair.source, c"SELECT v FROM t ORDER BY rowid");
    assert_eq!(unsafe { sqlite::sqlite3_step(reader) }, sqlite::SQLITE_ROW);
    let backup = BackupHandle::new(&pair);
    assert_eq!(backup.step(2), sqlite::SQLITE_OK);
    execute(pair.source, "COMMIT");
    let other = open(c"model-backup-source", sqlite::SQLITE_OPEN_READWRITE);
    execute(other, "UPDATE t SET v=43 WHERE rowid=-7");
    assert_eq!(backup.step(1), sqlite::SQLITE_OK);
    assert_eq!(backup.counters(), (pages - 3, pages));
    assert_eq!(scalar(pair.source, c"SELECT sum(v) FROM t"), 51);
    assert_eq!(
        unsafe { sqlite::sqlite3_finalize(reader) },
        sqlite::SQLITE_OK
    );
    assert_eq!(backup.step(1), sqlite::SQLITE_OK);
    assert_eq!(backup.counters(), (pages - 1, pages));
    backup.complete_after_model_conflict(pair.destination);
    assert_eq!(backup.finish(), sqlite::SQLITE_OK);
    assert_eq!(scalar(pair.destination, c"SELECT sum(v) FROM t"), 52);
    assert_eq!(unsafe { sqlite::sqlite3_close(other) }, sqlite::SQLITE_OK);
}

#[test]
fn backup_retained_source_keeps_its_identity_when_another_catalog_is_attached() {
    let mut pair = Pair::new(false);
    let attached = Database::new(pair.backend.clone(), 1, [65; 16]);
    attached.initialize().unwrap();
    pair._source_registration
        .configure_attachment("backup-aux", &attached)
        .unwrap();
    let old = std::mem::replace(&mut pair.source, std::ptr::null_mut());
    assert_eq!(unsafe { sqlite::sqlite3_close(old) }, sqlite::SQLITE_OK);
    pair.source = open(c"model-backup-source", sqlite::SQLITE_OPEN_READWRITE);
    let pages = scalar(pair.source, c"PRAGMA page_count");
    execute(pair.source, "BEGIN");
    let reader = prepare(pair.source, c"SELECT v FROM t ORDER BY rowid");
    assert_eq!(unsafe { sqlite::sqlite3_step(reader) }, sqlite::SQLITE_ROW);
    execute(pair.source, "COMMIT");
    let backup = BackupHandle::new(&pair);
    assert_eq!(backup.step(2), sqlite::SQLITE_OK);
    execute(
        pair.source,
        "ATTACH 'backup-aux' AS aux; SELECT count(*) FROM aux.sqlite_schema",
    );
    assert_eq!(backup.step(1), sqlite::SQLITE_OK);
    assert_eq!(backup.counters(), (pages - 3, pages));
    assert_eq!(backup.step(-1), sqlite::SQLITE_DONE);
    assert_eq!(backup.finish(), sqlite::SQLITE_OK);
    assert_eq!(scalar(pair.destination, c"SELECT sum(v) FROM t"), 51);
    assert_eq!(
        unsafe { sqlite::sqlite3_finalize(reader) },
        sqlite::SQLITE_OK
    );
}

#[test]
fn backup_bounded_local_updates_preserve_progress_and_refresh_copied_records() {
    let pair = Pair::new(false);
    let pages = scalar(pair.source, c"PRAGMA page_count");
    let backup = BackupHandle::new(&pair);
    assert_eq!(backup.step(2), sqlite::SQLITE_OK);
    assert_eq!(backup.counters(), (pages - 2, pages));
    execute(pair.source, "UPDATE t SET v=43 WHERE rowid=-7");
    execute(pair.source, "UPDATE wr SET v=78 WHERE k='key'");
    assert_eq!(backup.counters(), (pages - 2, pages));
    assert_eq!(backup.step(1), sqlite::SQLITE_OK);
    assert_eq!(backup.counters(), (pages - 3, pages));
    // The model validates writes against one store-wide version. Local source
    // commits make this retained destination candidate conservatively stale.
    // Native coverage below the adapter qualifies independent catalog commits.
    assert_eq!(backup.step(-1), sqlite::SQLITE_BUSY);
    assert_eq!(scalar(pair.destination, c"SELECT x FROM old"), 99);
    assert_eq!(backup.step(-1), sqlite::SQLITE_DONE);
    assert_eq!(backup.finish(), sqlite::SQLITE_OK);
    assert_eq!(scalar(pair.destination, c"SELECT sum(v) FROM t"), 52);
    assert_eq!(scalar(pair.destination, c"SELECT v FROM wr"), 78);
    assert_eq!(
        scalar(
            pair.destination,
            c"SELECT count(*) FROM t INDEXED BY sqlite_autoindex_t_1 WHERE v=43"
        ),
        1
    );
}

#[test]
fn backup_bounded_external_writes_between_local_commits_still_restart() {
    let pair = Pair::new(false);
    let pages = scalar(pair.source, c"PRAGMA page_count");
    let backup = BackupHandle::new(&pair);
    assert_eq!(backup.step(2), sqlite::SQLITE_OK);
    execute(pair.source, "UPDATE t SET v=43 WHERE rowid=-7");
    let writer = open(c"model-backup-source", sqlite::SQLITE_OPEN_READWRITE);
    execute(writer, "UPDATE t SET v=10 WHERE rowid=1007");
    execute(pair.source, "UPDATE wr SET v=78 WHERE k='key'");
    assert_eq!(backup.step(1), sqlite::SQLITE_OK);
    assert_eq!(backup.counters(), (pages - 1, pages));
    backup.complete_after_model_conflict(pair.destination);
    assert_eq!(backup.finish(), sqlite::SQLITE_OK);
    assert_eq!(scalar(pair.destination, c"SELECT sum(v) FROM t"), 53);
    assert_eq!(scalar(pair.destination, c"SELECT v FROM wr"), 78);
    assert_eq!(unsafe { sqlite::sqlite3_close(writer) }, sqlite::SQLITE_OK);
}

#[test]
fn backup_local_schema_changes_refresh_at_zero_budget_and_cancel_atomically() {
    let pair = Pair::new(false);
    let backup = BackupHandle::new(&pair);
    assert_eq!(backup.step(2), sqlite::SQLITE_OK);
    execute(
        pair.source,
        "CREATE TABLE added(x); INSERT INTO added VALUES(8); DROP TABLE wr",
    );
    let pages = scalar(pair.source, c"PRAGMA page_count");
    assert_eq!(backup.step(0), sqlite::SQLITE_OK);
    assert_eq!(backup.counters(), (pages - 2, pages));
    assert_eq!(backup.finish(), sqlite::SQLITE_OK);
    assert_eq!(scalar(pair.destination, c"SELECT x FROM old"), 99);
    // Cancellation also releases the import mark and destination reservation.
    let backup = BackupHandle::new(&pair);
    assert_eq!(backup.step(-1), sqlite::SQLITE_DONE);
    assert_eq!(backup.finish(), sqlite::SQLITE_OK);
    assert_eq!(scalar(pair.destination, c"SELECT x FROM added"), 8);
    assert_eq!(
        scalar(
            pair.destination,
            c"SELECT count(*) FROM sqlite_schema WHERE name='wr'"
        ),
        0
    );
}

#[test]
fn backup_source_restart_retains_the_original_destination_writer() {
    let pair = Pair::new(false);
    let backup = BackupHandle::new(&pair);
    assert_eq!(backup.step(2), sqlite::SQLITE_OK);
    let owners = pair.backend.active_writers();
    assert_eq!(owners.len(), 1);
    execute(
        pair.source,
        "BEGIN; UPDATE t SET v=43 WHERE rowid=-7; ROLLBACK",
    );
    assert_eq!(backup.step(0), sqlite::SQLITE_OK);
    assert_eq!(pair.backend.active_writers(), owners);
    // An external publication must retain the same destination admission too.
    let writer = open(c"model-backup-source", sqlite::SQLITE_OPEN_READWRITE);
    execute(writer, "UPDATE t SET v=43 WHERE rowid=-7");
    assert_eq!(backup.step(0), sqlite::SQLITE_OK);
    assert_eq!(pair.backend.active_writers(), owners);
    assert_eq!(backup.finish(), sqlite::SQLITE_OK);
    assert!(pair.backend.active_writers().is_empty());
    assert_eq!(unsafe { sqlite::sqlite3_close(writer) }, sqlite::SQLITE_OK);
}

#[test]
fn backup_wal_source_rollback_restarts_even_when_committed_contents_are_unchanged() {
    for query in [
        "BEGIN; UPDATE t SET v=43 WHERE rowid=-7; ROLLBACK",
        "BEGIN; UPDATE t SET v=v WHERE rowid=-7; ROLLBACK",
        "BEGIN; CREATE TABLE discarded(v); ROLLBACK",
        "SAVEPOINT s; UPDATE t SET v=43 WHERE rowid=-7; ROLLBACK TO s; RELEASE s",
    ] {
        let pair = Pair::new(false);
        let pages = scalar(pair.source, c"PRAGMA page_count");
        let backup = BackupHandle::new(&pair);
        assert_eq!(backup.step(2), sqlite::SQLITE_OK);
        execute(pair.source, query);
        assert_eq!(backup.counters(), (pages - 2, pages));
        assert_eq!(backup.step(0), sqlite::SQLITE_OK);
        assert_eq!(backup.counters(), (pages, pages), "{query}");
        assert_eq!(backup.step(1), sqlite::SQLITE_OK);
        assert_eq!(backup.counters(), (pages - 1, pages));
        assert_eq!(backup.step(-1), sqlite::SQLITE_DONE);
        assert_eq!(backup.finish(), sqlite::SQLITE_OK);
        assert_eq!(scalar(pair.destination, c"SELECT sum(v) FROM t"), 51);
    }
}

#[test]
fn backup_wal_source_rollbacks_without_writes_preserve_progress() {
    for query in [
        "BEGIN; ROLLBACK",
        "BEGIN; SELECT * FROM t; ROLLBACK",
        "BEGIN IMMEDIATE; ROLLBACK",
        "BEGIN; UPDATE t SET v=43 WHERE 0; ROLLBACK",
    ] {
        let pair = Pair::new(false);
        let pages = scalar(pair.source, c"PRAGMA page_count");
        let backup = BackupHandle::new(&pair);
        assert_eq!(backup.step(2), sqlite::SQLITE_OK);
        execute(pair.source, query);
        assert_eq!(backup.step(0), sqlite::SQLITE_OK);
        assert_eq!(backup.counters(), (pages - 2, pages), "{query}");
        assert_eq!(backup.step(1), sqlite::SQLITE_OK);
        assert_eq!(backup.counters(), (pages - 3, pages));
        assert_eq!(backup.finish(), sqlite::SQLITE_OK);
    }
}

#[test]
fn backup_wal_rollback_invalidates_progress_across_later_local_commits() {
    let pair = Pair::new(false);
    let pages = scalar(pair.source, c"PRAGMA page_count");
    let backup = BackupHandle::new(&pair);
    assert_eq!(backup.step(2), sqlite::SQLITE_OK);
    execute(pair.source, "UPDATE t SET v=43 WHERE rowid=-7; BEGIN; UPDATE t SET v=99 WHERE rowid=-7; ROLLBACK; UPDATE t SET v=10 WHERE rowid=1007");
    assert_eq!(backup.counters(), (pages - 2, pages));
    assert_eq!(backup.step(0), sqlite::SQLITE_OK);
    assert_eq!(backup.counters(), (pages, pages));
    assert_eq!(backup.step(1), sqlite::SQLITE_OK);
    assert_eq!(backup.counters(), (pages - 1, pages));
    assert_eq!(backup.step(1), sqlite::SQLITE_OK);
    assert_eq!(backup.counters(), (pages - 2, pages));
    backup.complete_after_model_conflict(pair.destination);
    assert_eq!(backup.finish(), sqlite::SQLITE_OK);
    assert_eq!(scalar(pair.destination, c"SELECT sum(v) FROM t"), 53);
}

#[test]
fn backup_wal_statement_rollback_distinguishes_full_abort_and_commit() {
    for mode in [
        "commit",
        "abort",
        "conflict-rollback",
        "no-write",
        "nested-savepoint",
    ] {
        let pair = Pair::new(false);
        let pages = scalar(pair.source, c"PRAGMA page_count");
        let backup = BackupHandle::new(&pair);
        assert_eq!(backup.step(2), sqlite::SQLITE_OK);
        execute(pair.source, "BEGIN");
        let restart = match mode {
            "no-write" => {
                assert_eq!(
                    exec(pair.source, "INSERT INTO t(v) VALUES(9)"),
                    sqlite::SQLITE_CONSTRAINT
                );
                execute(pair.source, "ROLLBACK");
                false
            }
            "conflict-rollback" => {
                assert_eq!(
                    exec(pair.source, "INSERT OR ROLLBACK INTO t(v) VALUES(8),(9)"),
                    sqlite::SQLITE_CONSTRAINT
                );
                true
            }
            "nested-savepoint" => {
                execute(pair.source, "SAVEPOINT s; UPDATE t SET v=43 WHERE rowid=-7; ROLLBACK TO s; RELEASE s; COMMIT");
                false
            }
            _ => {
                assert_eq!(
                    exec(pair.source, "INSERT INTO t(v) VALUES(8),(9)"),
                    sqlite::SQLITE_CONSTRAINT
                );
                execute(
                    pair.source,
                    if mode == "commit" {
                        "COMMIT"
                    } else {
                        "ROLLBACK"
                    },
                );
                mode == "abort"
            }
        };
        assert_eq!(backup.step(0), sqlite::SQLITE_OK);
        assert_eq!(
            backup.counters(),
            (if restart { pages } else { pages - 2 }, pages),
            "{mode}"
        );
        assert_eq!(backup.finish(), sqlite::SQLITE_OK);
        assert_eq!(scalar(pair.source, c"SELECT sum(v) FROM t"), 51);
        assert_eq!(scalar(pair.destination, c"SELECT x FROM old"), 99);
    }
}

#[test]
fn backup_bounded_preserves_free_allocation() {
    let pair = Pair::new(false);
    execute(pair.source, "DELETE FROM t WHERE rowid=-7");
    let pages = scalar(pair.source, c"PRAGMA page_count");
    let free = scalar(pair.source, c"PRAGMA freelist_count");
    assert!(free > 0);
    let backup = BackupHandle::new(&pair);
    assert_eq!(backup.step(1), sqlite::SQLITE_OK);
    assert_eq!(backup.counters(), (pages - 1, pages));
    assert_eq!(backup.step(-1), sqlite::SQLITE_DONE);
    assert_eq!(backup.finish(), sqlite::SQLITE_OK);
    assert_eq!(scalar(pair.destination, c"PRAGMA page_count"), pages);
    assert_eq!(scalar(pair.destination, c"PRAGMA freelist_count"), free);
    assert_eq!(scalar(pair.destination, c"SELECT sum(v) FROM t"), 9);
}

#[test]
fn backup_empty_source_finishes_at_zero_budget_and_materializes_one_page() {
    let pair = Pair::new(false);
    let empty = Database::new(pair.backend.clone(), 1, [63; 16]);
    empty.initialize().unwrap();
    let _registration = register(c"model-backup-empty", empty).unwrap();
    let source = open(c"model-backup-empty", sqlite::SQLITE_OPEN_READWRITE);
    assert_eq!(scalar(source, c"PRAGMA page_count"), 0);
    let backup = BackupHandle(unsafe {
        sqlite::sqlite3_backup_init(pair.destination, c"main".as_ptr(), source, c"main".as_ptr())
    });
    assert!(!backup.0.is_null());
    assert_eq!(backup.step(0), sqlite::SQLITE_DONE);
    assert_eq!(backup.counters(), (0, 0));
    assert_eq!(backup.finish(), sqlite::SQLITE_OK);
    assert_eq!(
        scalar(pair.destination, c"SELECT count(*) FROM sqlite_schema"),
        0
    );
    assert_eq!(scalar(pair.destination, c"PRAGMA page_count"), 1);
    assert_eq!(unsafe { sqlite::sqlite3_close(source) }, sqlite::SQLITE_OK);
}

#[test]
fn backup_bounded_retry_preserves_an_existing_source_reader() {
    let pair = Pair::new(false);
    execute(pair.source, "BEGIN; SELECT * FROM t");
    let pages = scalar(pair.source, c"PRAGMA page_count");
    let backup = BackupHandle::new(&pair);
    assert_eq!(backup.step(1), sqlite::SQLITE_OK);
    let writer = open(c"model-backup-source", sqlite::SQLITE_OPEN_READWRITE);
    execute(writer, "UPDATE t SET v=43 WHERE rowid=-7");
    // The model conservatively conflicts with every foreign publication. The
    // caller can retry the known failed commit without losing its source view.
    let mut busy = false;
    let mut done = false;
    for _ in 0..=2 * pages {
        match backup.step(1) {
            sqlite::SQLITE_OK => (),
            sqlite::SQLITE_BUSY => busy = true,
            sqlite::SQLITE_DONE => {
                done = true;
                break;
            }
            code => panic!("unexpected backup result {code}"),
        }
    }
    assert!(busy && done);
    assert_eq!(backup.finish(), sqlite::SQLITE_OK);
    assert_eq!(scalar(pair.destination, c"SELECT sum(v) FROM t"), 51);
    assert_eq!(scalar(pair.source, c"SELECT sum(v) FROM t"), 51);
    assert_eq!(unsafe { sqlite::sqlite3_get_autocommit(pair.source) }, 0);
    execute(pair.source, "COMMIT");
    assert_eq!(scalar(pair.source, c"SELECT sum(v) FROM t"), 52);
    assert_eq!(unsafe { sqlite::sqlite3_close(writer) }, sqlite::SQLITE_OK);
}

#[test]
fn backup_bounded_destination_writer_is_excluded_until_finish() {
    let pair = Pair::new(false);
    let backup = BackupHandle::new(&pair);
    assert_eq!(backup.step(1), sqlite::SQLITE_OK);
    let writer = open(c"model-backup-destination", sqlite::SQLITE_OPEN_READWRITE);
    assert_eq!(
        exec(writer, "INSERT INTO old VALUES(7)"),
        sqlite::SQLITE_BUSY
    );
    assert_eq!(backup.finish(), sqlite::SQLITE_OK);
    execute(writer, "INSERT INTO old VALUES(7)");
    assert_eq!(scalar(writer, c"SELECT sum(x) FROM old"), 106);
    assert_eq!(unsafe { sqlite::sqlite3_close(writer) }, sqlite::SQLITE_OK);
}

#[test]
fn backup_attached_destination_reserves_only_the_selected_catalog() {
    let mut pair = Pair::new(false);
    let attached = Database::new(pair.backend.clone(), 1, [64; 16]);
    attached.initialize().unwrap();
    pair._destination_registration
        .configure_attachment("backup-aux", &attached)
        .unwrap();
    let old = std::mem::replace(&mut pair.destination, std::ptr::null_mut());
    assert_eq!(unsafe { sqlite::sqlite3_close(old) }, sqlite::SQLITE_OK);
    pair.destination = open(c"model-backup-destination", sqlite::SQLITE_OPEN_READWRITE);
    execute(
        pair.destination,
        "ATTACH 'backup-aux' AS aux; CREATE TABLE aux.old(x); INSERT INTO aux.old VALUES(8)",
    );
    let main_writer = open(c"model-backup-destination", sqlite::SQLITE_OPEN_READWRITE);
    execute(main_writer, "BEGIN IMMEDIATE");
    let backup = BackupHandle(unsafe {
        sqlite::sqlite3_backup_init(
            pair.destination,
            c"aux".as_ptr(),
            pair.source,
            c"main".as_ptr(),
        )
    });
    assert!(!backup.0.is_null());
    assert_eq!(backup.step(1), sqlite::SQLITE_OK);
    assert_eq!(backup.step(-1), sqlite::SQLITE_DONE);
    assert_eq!(backup.finish(), sqlite::SQLITE_OK);
    execute(main_writer, "ROLLBACK");
    assert_eq!(scalar(pair.destination, c"SELECT x FROM main.old"), 99);
    assert_eq!(scalar(pair.destination, c"PRAGMA main.schema_version"), 99);
    assert_eq!(scalar(pair.destination, c"SELECT sum(v) FROM aux.t"), 51);
    assert_eq!(
        unsafe { sqlite::sqlite3_close(main_writer) },
        sqlite::SQLITE_OK
    );
}
