#include <assert.h>
#include <stdio.h>
#include <string.h>
#include "sqlite3.h"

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
static void mode(sqlite3 *db, const char *sql, const char *expected) {
    sqlite3_stmt *s = row(db, sql);
    assert(strcmp((const char *)sqlite3_column_text(s, 0), expected) == 0);
    assert(sqlite3_step(s) == SQLITE_DONE && sqlite3_finalize(s) == SQLITE_OK);
}
static void value(sqlite3 *db, const char *sql, int expected) {
    sqlite3_stmt *s = row(db, sql);
    assert(sqlite3_column_int(s, 0) == expected);
    assert(sqlite3_step(s) == SQLITE_DONE && sqlite3_finalize(s) == SQLITE_OK);
}
static sqlite3 *open_db(const char *base, unsigned serial, int wal) {
    char *path = sqlite3_mprintf("%s-%u", base, serial);
    assert(path);
    sqlite3 *db = 0;
    assert(sqlite3_open(path, &db) == SQLITE_OK);
    sqlite3_free(path);
    sqlite3_extended_result_codes(db, 1);
    mode(db, wal ? "PRAGMA journal_mode=WAL" : "PRAGMA journal_mode=DELETE", wal ? "wal" : "delete");
    run(db, "CREATE TABLE t(id INTEGER PRIMARY KEY,v UNIQUE); INSERT INTO t VALUES(1,10)");
    return db;
}
static sqlite3 *peer(sqlite3 *a) {
    sqlite3 *b = 0;
    assert(sqlite3_open(sqlite3_db_filename(a, "main"), &b) == SQLITE_OK);
    sqlite3_extended_result_codes(b, 1);
    return b;
}
int main(int argc, char **argv) {
    assert(argc == 2 && sqlite3_libversion_number() == 3050004);
    unsigned serial = 0;
    for (int wal = 0; wal < 2; ++wal) {
        for (unsigned finish = 0; finish < 3; ++finish) {
            sqlite3 *a = open_db(argv[1], serial++, wal), *b = peer(a);
            sqlite3_stmt *s = row(a, "PRAGMA journal_mode");
            assert(sqlite3_txn_state(a, "main") == SQLITE_TXN_NONE);
            run(a, "INSERT INTO t VALUES(2,20)");
            assert(sqlite3_get_autocommit(a) && sqlite3_txn_state(a, "main") == SQLITE_TXN_WRITE);
            value(b, "SELECT count(*) FROM t", 1);
            assert(code(a, "SAVEPOINT newmark") == SQLITE_BUSY);
            if (finish == 0) assert(sqlite3_step(s) == SQLITE_DONE);
            if (finish == 1) assert(sqlite3_reset(s) == SQLITE_OK);
            assert(sqlite3_finalize(s) == SQLITE_OK);
            assert(sqlite3_txn_state(a, "main") == SQLITE_TXN_NONE);
            value(b, "SELECT v FROM t WHERE id=2", 20);
            assert(sqlite3_close(b) == SQLITE_OK && sqlite3_close(a) == SQLITE_OK);
        }
    }
    puts("PASS journal query defers later writes through Done, reset and finalize");
    for (unsigned savepoint = 0; savepoint < 2; ++savepoint) {
        sqlite3 *a = open_db(argv[1], serial++, 1), *b = peer(a);
        run(a, savepoint ? "SAVEPOINT outer" : "BEGIN");
        sqlite3_stmt *s = row(a, "PRAGMA journal_mode");
        run(a, "UPDATE t SET v=11 WHERE id=1");
        const char *finish = savepoint ? "RELEASE outer" : "COMMIT";
        assert(code(a, finish) == SQLITE_BUSY && !sqlite3_get_autocommit(a));
        value(b, "SELECT v FROM t WHERE id=1", 10);
        assert(sqlite3_finalize(s) == SQLITE_OK && !sqlite3_get_autocommit(a));
        run(a, finish); value(b, "SELECT v FROM t WHERE id=1", 11);
        assert(sqlite3_close(b) == SQLITE_OK && sqlite3_close(a) == SQLITE_OK);
    }
    puts("PASS journal query blocks explicit COMMIT and outer RELEASE");
    for (int wal = 0; wal < 2; ++wal) {
        sqlite3 *a = open_db(argv[1], serial++, wal), *b = peer(a);
        sqlite3_stmt *s = row(a, "PRAGMA journal_mode");
        run(a, "INSERT INTO t VALUES(2,20)");
        assert(code(a, "INSERT INTO t VALUES(3,30),(4,20)") == SQLITE_CONSTRAINT_UNIQUE);
        value(a, "SELECT count(*) FROM t", 2);
        value(b, "SELECT count(*) FROM t", 1);
        assert(sqlite3_get_autocommit(a) && sqlite3_txn_state(a, "main") == SQLITE_TXN_WRITE);
        assert(sqlite3_finalize(s) == SQLITE_OK);
        value(b, "SELECT count(*) FROM t", 2);
        assert(sqlite3_close(b) == SQLITE_OK && sqlite3_close(a) == SQLITE_OK);
    }
    puts("PASS statement ABORT preserves earlier private writes under the journal query");
    sqlite3 *a = open_db(argv[1], serial++, 1), *b = peer(a);
    sqlite3_stmt *s = row(a, "PRAGMA journal_mode"), *second = row(a, "PRAGMA journal_mode=WAL");
    run(a, "INSERT INTO t VALUES(2,20)");
    assert(sqlite3_finalize(s) == SQLITE_OK);
    value(b, "SELECT count(*) FROM t", 1);
    assert(sqlite3_finalize(second) == SQLITE_OK);
    value(b, "SELECT count(*) FROM t", 2);
    assert(sqlite3_close(b) == SQLITE_OK && sqlite3_close(a) == SQLITE_OK);
    puts("PASS only the final journal cursor releases implicit completion");
    a = open_db(argv[1], serial++, 1); b = peer(a);
    s = row(a, "PRAGMA journal_mode");
    run(a, "BEGIN; INSERT INTO t VALUES(2,20); ROLLBACK; INSERT INTO t VALUES(3,30)");
    value(b, "SELECT count(*) FROM t", 1);
    assert(sqlite3_finalize(s) == SQLITE_OK);
    value(b, "SELECT id FROM t WHERE id<>1", 3);
    assert(sqlite3_close(b) == SQLITE_OK && sqlite3_close(a) == SQLITE_OK);
    puts("PASS rollback keeps the journal cursor alive for later writes");
    a = open_db(argv[1], serial++, 1); b = peer(a);
    run(a, "PRAGMA foreign_keys=ON; CREATE TABLE child(id INTEGER REFERENCES t(id) DEFERRABLE INITIALLY DEFERRED)");
    s = row(a, "PRAGMA journal_mode");
    run(a, "INSERT INTO child VALUES(99)");
    value(b, "SELECT count(*) FROM child", 0);
    assert(sqlite3_step(s) == SQLITE_CONSTRAINT_FOREIGNKEY);
    assert(sqlite3_get_autocommit(a) && sqlite3_txn_state(a, "main") == SQLITE_TXN_NONE);
    assert(sqlite3_finalize(s) == SQLITE_CONSTRAINT_FOREIGNKEY);
    value(a, "SELECT count(*) FROM child", 0);
    run(a, "INSERT INTO child VALUES(1)"); value(b, "SELECT count(*) FROM child", 1);
    assert(sqlite3_close(b) == SQLITE_OK && sqlite3_close(a) == SQLITE_OK);
    puts("PASS deferred foreign-key failure at journal completion rolls back the transaction");
    a = open_db(argv[1], serial++, 1); b = peer(a);
    s = row(a, "PRAGMA journal_mode");
    run(a, "INSERT INTO t VALUES(2,20)"); sqlite3_interrupt(a);
    assert(sqlite3_step(s) == SQLITE_INTERRUPT);
    assert(sqlite3_get_autocommit(a) && sqlite3_txn_state(a, "main") == SQLITE_TXN_NONE);
    assert(sqlite3_finalize(s) == SQLITE_INTERRUPT);
    value(a, "SELECT count(*) FROM t", 1); value(b, "SELECT count(*) FROM t", 1);
    assert(sqlite3_close(b) == SQLITE_OK && sqlite3_close(a) == SQLITE_OK);
    puts("PASS interrupting the journal cursor rolls back its deferred writes");

    a = open_db(argv[1], serial++, 1); b = peer(a);
    s = row(a, "PRAGMA journal_mode");
    run(a, "INSERT INTO t VALUES(2,20)");
    assert(code(a, "INSERT OR FAIL INTO t VALUES(3,30),(4,20)") == SQLITE_CONSTRAINT_UNIQUE);
    value(a, "SELECT count(*) FROM t", 3); value(b, "SELECT count(*) FROM t", 1);
    assert(sqlite3_finalize(s) == SQLITE_OK); value(b, "SELECT count(*) FROM t", 3);
    assert(sqlite3_close(b) == SQLITE_OK && sqlite3_close(a) == SQLITE_OK);
    puts("PASS FAIL retains partial statement effects until the journal query finishes");
    a = open_db(argv[1], serial++, 1); b = peer(a);
    s = row(a, "PRAGMA journal_mode");
    value(a, "SELECT v FROM t", 10);
    assert(sqlite3_txn_state(a, "main") == SQLITE_TXN_READ);
    run(b, "UPDATE t SET v=11"); value(a, "SELECT v FROM t", 10);
    assert(sqlite3_finalize(s) == SQLITE_OK);
    assert(sqlite3_txn_state(a, "main") == SQLITE_TXN_NONE);
    value(a, "SELECT v FROM t", 11);
    assert(sqlite3_close(b) == SQLITE_OK && sqlite3_close(a) == SQLITE_OK);
    puts("PASS journal query holds a later read view until its cursor finishes");
    a = open_db(argv[1], serial++, 1); b = peer(a);
    s = row(a, "PRAGMA journal_mode");
    run(a, "INSERT INTO t VALUES(2,20); CREATE INDEX ix ON t(v)");
    assert(code(a, "DROP TABLE t") == SQLITE_LOCKED);
    assert(code(a, "DROP INDEX ix") == SQLITE_LOCKED);
    assert(sqlite3_txn_state(a, "main") == SQLITE_TXN_WRITE);
    value(a, "SELECT count(*) FROM t INDEXED BY ix", 2);
    value(b, "SELECT count(*) FROM t", 1);
    assert(sqlite3_finalize(s) == SQLITE_OK);
    value(b, "SELECT count(*) FROM t INDEXED BY ix", 2);
    run(a, "DROP INDEX ix; DROP TABLE t");
    assert(sqlite3_close(b) == SQLITE_OK && sqlite3_close(a) == SQLITE_OK);
    puts("PASS journal query refuses DROP and preserves prior private schema and rows");
    a = open_db(argv[1], serial++, 1); b = peer(a);
    sqlite3_stmt *stale = 0;
    assert(sqlite3_prepare_v2(a, "SELECT * FROM t ORDER BY id", -1, &stale, 0) == SQLITE_OK);
    s = row(a, "PRAGMA journal_mode");
    run(a, "INSERT INTO t VALUES(2,20); ALTER TABLE t ADD COLUMN z DEFAULT 7");
    assert(sqlite3_step(stale) == SQLITE_ROW && sqlite3_column_count(stale) == 3);
    assert(sqlite3_column_int(stale, 2) == 7 && sqlite3_step(stale) == SQLITE_ROW);
    assert(sqlite3_column_int(stale, 0) == 2 && sqlite3_finalize(stale) == SQLITE_OK);
    value(b, "SELECT count(*) FROM t", 1);
    assert(sqlite3_finalize(s) == SQLITE_OK); value(b, "SELECT sum(z) FROM t", 14);
    assert(sqlite3_close(b) == SQLITE_OK && sqlite3_close(a) == SQLITE_OK);
    puts("PASS schema reprepare preserves private changes held by the journal query");
    a = open_db(argv[1], serial++, 1); b = peer(a);
    s = row(a, "PRAGMA journal_mode");
    sqlite3_stmt *writer = row(a, "INSERT INTO t VALUES(2,20) RETURNING id");
    assert(sqlite3_finalize(s) == SQLITE_OK); value(b, "SELECT count(*) FROM t", 1);
    assert(sqlite3_finalize(writer) == SQLITE_OK); value(b, "SELECT count(*) FROM t", 2);
    assert(sqlite3_close(b) == SQLITE_OK && sqlite3_close(a) == SQLITE_OK);
    puts("PASS a joined RETURNING writer can finish after the journal query");

    for (unsigned finish = 0; finish < 3; ++finish) {
        a = open_db(argv[1], serial++, 0); b = peer(a);
        s = row(a, "PRAGMA journal_mode"); run(a, "INSERT INTO t VALUES(2,20)");
        sqlite3_stmt *reader = row(b, "SELECT * FROM t");
        int rc = finish == 0 ? sqlite3_step(s) : finish == 1 ? sqlite3_reset(s) : sqlite3_finalize(s);
        assert(rc == SQLITE_BUSY && sqlite3_txn_state(a, "main") == SQLITE_TXN_NONE);
        if (finish < 2) assert(sqlite3_finalize(s) == (finish == 0 ? SQLITE_BUSY : SQLITE_OK));
        assert(sqlite3_finalize(reader) == SQLITE_OK);
        value(b, "SELECT count(*) FROM t", 1);
        assert(sqlite3_close(b) == SQLITE_OK && sqlite3_close(a) == SQLITE_OK);
    }
    puts("PASS journal completion BUSY rolls back deferred writes on Done, reset and finalize");
    return 0;
}
