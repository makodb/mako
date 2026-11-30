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
static void mode(sqlite3 *db, const char *sql, const char *expected) {
    int state = sqlite3_txn_state(db, "main");
    int autocommit = sqlite3_get_autocommit(db);
    sqlite3_stmt *s = row(db, sql);
    assert(strcmp((const char *)sqlite3_column_text(s, 0), expected) == 0);
    assert(sqlite3_step(s) == SQLITE_DONE && sqlite3_finalize(s) == SQLITE_OK);
    assert(sqlite3_txn_state(db, "main") == state);
    assert(sqlite3_get_autocommit(db) == autocommit);
}
static Connections open_set(const char *base, unsigned serial, int wal) {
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
    run(db.a, wal ? "PRAGMA journal_mode=WAL" : "PRAGMA journal_mode=DELETE");
    run(db.a, "CREATE TABLE t(id INTEGER PRIMARY KEY,v); INSERT INTO t VALUES(1,10),(2,20)");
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
        "UPDATE t SET v=10 WHERE id=1", "UPDATE t SET v=11 WHERE id=99",
        "UPDATE t SET v=11 WHERE id=1", "PRAGMA user_version=0"
    };
    for (unsigned i = 0; i < sizeof(writes)/sizeof(*writes); ++i) {
        Connections db = open_set(argv[1], serial++, 1);
        sqlite3_stmt *s = row(db.b, "SELECT v FROM t ORDER BY id");
        run(db.a, writes[i]);
        if (i < 3) assert(sqlite3_changes(db.a) == (i == 1 ? 0 : 1));
        assert(code(db.b, "BEGIN IMMEDIATE") == (i < 2 ? SQLITE_OK : SQLITE_BUSY_SNAPSHOT));
        if (i < 2) run(db.b, "ROLLBACK");
        else assert(sqlite3_get_autocommit(db.b));
        assert(sqlite3_step(s) == SQLITE_ROW && sqlite3_column_int(s, 0) == 20);
        assert(sqlite3_finalize(s) == SQLITE_OK);
        run(db.b, "BEGIN IMMEDIATE; ROLLBACK");
        close_set(db);
    }
    puts("PASS no-op UPDATE counts rows without invalidating a foreign snapshot");

    Connections db = open_set(argv[1], serial++, 0);
    mode(db.a, "PRAGMA journal_mode=pErSiSt", "persist");
    mode(db.b, "PRAGMA journal_mode", "delete");
    run(db.a, "SAVEPOINT outer; SELECT * FROM t");
    mode(db.a, "PRAGMA journal_mode=TRUNCATE", "truncate");
    run(db.a, "ROLLBACK TO outer; RELEASE outer");
    mode(db.a, "PRAGMA journal_mode", "truncate");
    run(db.a, "BEGIN IMMEDIATE");
    mode(db.a, "PRAGMA journal_mode=PERSIST", "persist");
    run(db.a, "ROLLBACK");
    mode(db.a, "PRAGMA journal_mode=unrecognized_mode", "persist");
    sqlite3 *reopened = 0;
    assert(sqlite3_open(sqlite3_db_filename(db.a, "main"), &reopened) == SQLITE_OK);
    mode(reopened, "PRAGMA journal_mode", "delete");
    assert(sqlite3_close(reopened) == SQLITE_OK);
    close_set(db);
    puts("PASS rollback variants are connection-local and survive transaction undo");

    const char *transactions[] = {
        "BEGIN IMMEDIATE",
        "BEGIN; UPDATE t SET v=11 WHERE id=99",
        "BEGIN; UPDATE t SET v=10 WHERE id=1",
        "BEGIN; UPDATE t SET v=11 WHERE id=1",
        "BEGIN; SAVEPOINT s; UPDATE t SET v=11 WHERE id=1; ROLLBACK TO s; RELEASE s",
        "SAVEPOINT s; SELECT * FROM t",
        "BEGIN; PRAGMA user_version=0",
        "BEGIN; CREATE TABLE IF NOT EXISTS t(id INTEGER PRIMARY KEY,v)"
    };
    for (unsigned i = 0; i < sizeof(transactions)/sizeof(*transactions); ++i) {
        db = open_set(argv[1], serial++, 0);
        const char *expected = i == 3 || i == 4 || i == 6 ? "delete" : "persist";
        run(db.a, transactions[i]);
        mode(db.a, "PRAGMA journal_mode=PERSIST", expected);
        run(db.a, "ROLLBACK");
        mode(db.a, "PRAGMA journal_mode", expected);
        close_set(db);
    }
    puts("PASS variant changes depend on modification, including undone writes and identical cookies");

    db = open_set(argv[1], serial++, 0);
    run(db.a, "BEGIN; SAVEPOINT original");
    sqlite3_stmt *s = row(db.a, "SELECT v FROM t ORDER BY id");
    run(db.b, "BEGIN; SELECT * FROM t");
    assert(code(db.a, "BEGIN EXCLUSIVE") == SQLITE_BUSY);
    mode(db.a, "PRAGMA journal_mode=PERSIST", "persist");
    assert(code(db.c, "SELECT * FROM t") == SQLITE_BUSY);
    run(db.a, "ROLLBACK TO original; COMMIT");
    mode(db.a, "PRAGMA journal_mode", "persist");
    assert(code(db.c, "SELECT * FROM t") == SQLITE_BUSY);
    assert(sqlite3_step(s) == SQLITE_ROW && sqlite3_column_int(s, 0) == 20);
    assert(sqlite3_finalize(s) == SQLITE_OK);
    run(db.c, "SELECT * FROM t");
    run(db.b, "ROLLBACK");
    close_set(db);
    puts("PASS variant changes retain Pending exclusion and the original reader");

    const char *requests[] = {
        "PRAGMA journal_mode=DELETE", "PRAGMA journal_mode=PERSIST",
        "PRAGMA journal_mode=TRUNCATE", "PRAGMA journal_mode=WAL",
        "PRAGMA journal_mode=MEMORY", "PRAGMA journal_mode=OFF"
    };
    for (int wal = 0; wal < 2; ++wal) {
        db = open_set(argv[1], serial++, wal);
        run(db.a, "BEGIN IMMEDIATE; UPDATE t SET v=11 WHERE id=1");
        for (unsigned i = 0; i < sizeof(requests)/sizeof(*requests); ++i) {
            mode(db.a, requests[i], wal ? "wal" : "delete");
            assert(code(db.b, "BEGIN IMMEDIATE") == SQLITE_BUSY);
        }
        run(db.a, "ROLLBACK");
        mode(db.a, "PRAGMA journal_mode", wal ? "wal" : "delete");
        close_set(db);
    }
    puts("PASS modified transactions ignore recognized requests without switching policy");
}
