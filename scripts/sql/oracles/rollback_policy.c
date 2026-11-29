#include <assert.h>
#include <stdio.h>
#include <string.h>
#include "sqlite3.h"

typedef struct { sqlite3 *a, *b, *c; } Connections;
static int code(sqlite3 *db, const char *sql) {
    return sqlite3_exec(db, sql, 0, 0, 0);
}
static void run(sqlite3 *db, const char *sql) {
    int rc = code(db, sql);
    if (rc) fprintf(stderr, "%s: %d %s\n", sql, rc, sqlite3_errmsg(db));
    assert(rc == SQLITE_OK);
}
static sqlite3_stmt *row(sqlite3 *db, const char *sql) {
    sqlite3_stmt *s = 0;
    assert(sqlite3_prepare_v2(db, sql, -1, &s, 0) == SQLITE_OK);
    assert(sqlite3_step(s) == SQLITE_ROW);
    return s;
}
static void value(sqlite3 *db, const char *sql, int expected) {
    sqlite3_stmt *s = row(db, sql);
    assert(sqlite3_column_int(s, 0) == expected);
    assert(sqlite3_step(s) == SQLITE_DONE);
    assert(sqlite3_finalize(s) == SQLITE_OK);
}
static Connections open_set(const char *base, unsigned serial) {
    char *path = sqlite3_mprintf("%s-%u", base, serial);
    assert(path);
    Connections db = {0};
    assert(sqlite3_open(path, &db.a) == SQLITE_OK);
    assert(sqlite3_open(path, &db.b) == SQLITE_OK);
    assert(sqlite3_open(path, &db.c) == SQLITE_OK);
    sqlite3_free(path);
    sqlite3_extended_result_codes(db.a, 1);
    sqlite3_extended_result_codes(db.b, 1);
    sqlite3_extended_result_codes(db.c, 1);
    run(db.a, "PRAGMA journal_mode=DELETE; CREATE TABLE t(id INTEGER PRIMARY KEY,v); INSERT INTO t VALUES(1,10),(2,20)");
    return db;
}
static void close_set(Connections db) {
    assert(sqlite3_close(db.c) == SQLITE_OK);
    assert(sqlite3_close(db.b) == SQLITE_OK);
    assert(sqlite3_close(db.a) == SQLITE_OK);
}
int main(int argc, char **argv) {
    assert(argc == 2 && sqlite3_libversion_number() == 3050004);
    unsigned serial = 0;
    const char *writes[] = {
        "BEGIN IMMEDIATE",
        "BEGIN; UPDATE t SET v=11 WHERE id=99",
        "BEGIN; DELETE FROM t WHERE id=99",
        "BEGIN; UPDATE t SET v=10 WHERE id=1",
        "BEGIN; SAVEPOINT s; UPDATE t SET v=11 WHERE id=1; ROLLBACK TO s; RELEASE s"
    };
    for (unsigned i = 0; i < sizeof(writes)/sizeof(*writes); ++i) {
        Connections db = open_set(argv[1], serial++);
        run(db.a, writes[i]); run(db.b, "BEGIN; SELECT * FROM t");
        assert(code(db.c, "BEGIN IMMEDIATE") == SQLITE_BUSY);
        assert(code(db.a, "COMMIT") == SQLITE_BUSY);
        assert(!sqlite3_get_autocommit(db.a));
        assert(sqlite3_txn_state(db.a, "main") == SQLITE_TXN_WRITE);
        assert(code(db.c, "SELECT * FROM t") == SQLITE_BUSY);
        value(db.b, "SELECT sum(v) FROM t", 30);
        run(db.b, "ROLLBACK"); run(db.a, "COMMIT");
        value(db.c, "SELECT sum(v) FROM t", 30);
        close_set(db);
    }
    puts("PASS empty, zero-row, unchanged and undone writers retain Pending on COMMIT BUSY");

    Connections db = open_set(argv[1], serial++);
    run(db.b, "BEGIN; SELECT * FROM t");
    sqlite3_stmt *s = 0;
    assert(sqlite3_prepare_v2(db.a, "BEGIN EXCLUSIVE", -1, &s, 0) == SQLITE_OK);
    for (unsigned i = 0; i < 12; ++i) {
        assert(sqlite3_step(s) == SQLITE_BUSY);
        assert(sqlite3_get_autocommit(db.a));
        value(db.c, "SELECT count(*) FROM t", 2);
    }
    run(db.b, "ROLLBACK");
    assert(sqlite3_step(s) == SQLITE_DONE);
    assert(sqlite3_finalize(s) == SQLITE_OK);
    assert(!sqlite3_get_autocommit(db.a));
    assert(code(db.c, "SELECT * FROM t") == SQLITE_BUSY);
    run(db.a, "ROLLBACK"); value(db.c, "SELECT count(*) FROM t", 2);
    close_set(db);
    puts("PASS fresh EXCLUSIVE refusal releases each candidate and the same statement retries");

    for (unsigned live = 0; live < 2; ++live) {
        for (unsigned rollback = 0; rollback < 2; ++rollback) {
            db = open_set(argv[1], serial++);
            run(db.a, "BEGIN; SAVEPOINT pending_reader");
            s = row(db.a, "SELECT v FROM t ORDER BY id");
            if (!live) { assert(sqlite3_finalize(s) == SQLITE_OK); s = 0; }
            run(db.b, "BEGIN; SELECT * FROM t");
            assert(code(db.a, "BEGIN EXCLUSIVE") == SQLITE_BUSY);
            assert(sqlite3_txn_state(db.a, "main") == SQLITE_TXN_READ);
            run(db.a, "ROLLBACK TO pending_reader");
            assert(code(db.c, "SELECT * FROM t") == SQLITE_BUSY);
            run(db.a, rollback ? "ROLLBACK" : "COMMIT");
            assert(sqlite3_get_autocommit(db.a));
            assert(code(db.c, "SELECT * FROM t") == (live ? SQLITE_BUSY : SQLITE_OK));
            if (s) {
                assert(sqlite3_step(s) == SQLITE_ROW);
                assert(sqlite3_column_int(s, 0) == 20);
                assert(sqlite3_finalize(s) == SQLITE_OK);
            }
            value(db.c, "SELECT count(*) FROM t", 2); run(db.b, "ROLLBACK");
            close_set(db);
        }
    }
    puts("PASS read-only completion keeps Pending exactly while an unfinished reader remains");

    db = open_set(argv[1], serial++);
    run(db.a, "SAVEPOINT outer; UPDATE t SET v=11 WHERE id=1");
    run(db.b, "BEGIN; SELECT * FROM t");
    assert(code(db.a, "RELEASE outer") == SQLITE_BUSY);
    assert(!sqlite3_get_autocommit(db.a));
    value(db.a, "SELECT v FROM t WHERE id=1", 11);
    assert(code(db.c, "SELECT * FROM t") == SQLITE_BUSY);
    run(db.a, "ROLLBACK TO outer; UPDATE t SET v=21 WHERE id=2");
    run(db.b, "ROLLBACK"); run(db.a, "RELEASE outer");
    value(db.c, "SELECT sum(v) FROM t", 31);
    close_set(db);
    puts("PASS outermost RELEASE BUSY preserves marks and private rows");

    db = open_set(argv[1], serial++);
    run(db.b, "BEGIN; SELECT * FROM t");
    s = row(db.a, "INSERT INTO t VALUES(3,30) RETURNING id");
    assert(sqlite3_step(s) == SQLITE_BUSY);
    assert(sqlite3_get_autocommit(db.a));
    assert(sqlite3_txn_state(db.a, "main") == SQLITE_TXN_NONE);
    value(db.c, "SELECT count(*) FROM t WHERE id=3", 0);
    run(db.b, "ROLLBACK");
    assert(sqlite3_step(s) == SQLITE_ROW);
    assert(sqlite3_step(s) == SQLITE_DONE);
    assert(sqlite3_finalize(s) == SQLITE_OK);
    value(db.c, "SELECT v FROM t WHERE id=3", 30);
    close_set(db);
    puts("PASS automatic RETURNING BUSY rolls back before a caller-driven restart");

    db = open_set(argv[1], serial++);
    run(db.a, "BEGIN"); s = row(db.a, "SELECT v FROM t ORDER BY id");
    run(db.a, "COMMIT"); run(db.b, "BEGIN; SELECT * FROM t");
    assert(code(db.a, "BEGIN EXCLUSIVE") == SQLITE_BUSY);
    assert(sqlite3_get_autocommit(db.a));
    assert(code(db.c, "SELECT * FROM t") == SQLITE_BUSY);
    run(db.b, "ROLLBACK");
    run(db.a, "BEGIN EXCLUSIVE; SAVEPOINT s; UPDATE t SET v=99; ROLLBACK TO s; RELEASE s");
    assert(code(db.c, "SELECT * FROM t") == SQLITE_BUSY);
    run(db.a, "ROLLBACK"); value(db.c, "SELECT sum(v) FROM t", 30);
    assert(sqlite3_step(s) == SQLITE_ROW && sqlite3_column_int(s, 0) == 20);
    assert(sqlite3_finalize(s) == SQLITE_OK);
    close_set(db);
    puts("PASS completed own reader survives pending EXCLUSIVE, savepoint undo and rollback");

    db = open_set(argv[1], serial++);
    run(db.a, "BEGIN IMMEDIATE; UPDATE t SET v=11 WHERE id=1");
    assert(code(db.a, "BEGIN EXCLUSIVE") == SQLITE_ERROR);
    value(db.b, "SELECT v FROM t WHERE id=1", 10); run(db.a, "COMMIT");
    s = row(db.a, "INSERT INTO t VALUES(3,30) RETURNING id");
    run(db.a, "BEGIN EXCLUSIVE"); value(db.b, "SELECT count(*) FROM t", 2);
    assert(sqlite3_step(s) == SQLITE_DONE && sqlite3_finalize(s) == SQLITE_OK);
    run(db.a, "COMMIT"); close_set(db);
    puts("PASS EXCLUSIVE does not strengthen a writer that already exists");

    db = open_set(argv[1], serial++);
    const char *queries[] = {"PRAGMA journal_mode", "PRAGMA journal_mode=DELETE", "PRAGMA journal_mode=unrecognized_mode"};
    for (unsigned mode = 0; mode < 3; ++mode) {
        if (mode) run(db.a, mode == 1 ? "BEGIN; SELECT * FROM t" : "BEGIN IMMEDIATE");
        int state = sqlite3_txn_state(db.a, "main");
        int autocommit = sqlite3_get_autocommit(db.a);
        for (unsigned i = 0; i < sizeof(queries)/sizeof(*queries); ++i) {
            s = row(db.a, queries[i]);
            assert(strcmp((const char *)sqlite3_column_text(s, 0), "delete") == 0);
            assert(sqlite3_step(s) == SQLITE_DONE && sqlite3_finalize(s) == SQLITE_OK);
            assert(sqlite3_txn_state(db.a, "main") == state);
            assert(sqlite3_get_autocommit(db.a) == autocommit);
        }
        if (mode) run(db.a, "ROLLBACK");
    }
    close_set(db);
    puts("PASS DELETE policy query and idempotent requests preserve transaction state");
}
