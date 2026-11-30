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
    run(db, "CREATE TABLE t(v); INSERT INTO t VALUES(1),(10)");
    return db;
}
static sqlite3 *peer(sqlite3 *a) {
    sqlite3 *b = 0;
    assert(sqlite3_open(sqlite3_db_filename(a, "main"), &b) == SQLITE_OK);
    sqlite3_extended_result_codes(b, 1);
    return b;
}

static unsigned request_matrix(const char *base, unsigned serial) {
    const char *requests[] = {"off", "o", "OFF", "", "d", "p", "t", "m", "w", "wa", "mvcc", "experimental_mvcc", "wal2", "unknown", "offx", " off"};
    // Expected names come from the pinned SQLite parser, not the Mako adapter.
    const char *targets[] = {"off", "off", "off", "delete", "delete", "persist", "truncate", "memory", "wal", "wal", 0, 0, 0, 0, 0, 0};
    for (unsigned initial = 0; initial < 3; ++initial) {
        for (unsigned active = 0; active < 4; ++active) {
            for (unsigned i = 0; i < sizeof(requests)/sizeof(*requests); ++i) {
                sqlite3 *a = open_db(base, serial++, initial == 1);
                if (initial == 2) mode(a, "PRAGMA journal_mode=OFF", "off");
                const char *current = initial == 0 ? "delete" : initial == 1 ? "wal" : "off";
                if (active == 1) run(a, "BEGIN");
                if (active == 2) run(a, "BEGIN IMMEDIATE");
                if (active == 3) run(a, "BEGIN IMMEDIATE; UPDATE t SET v=v+1");
                int changes_class = targets[i] && ((initial == 1) != (strcmp(targets[i], "wal") == 0));
                int guarded = changes_class && (active == 1 || active == 2);
                char *sql = sqlite3_mprintf("PRAGMA journal_mode='%q'", requests[i]);
                if (guarded) {
                    assert(code(a, sql) == SQLITE_ERROR);
                    assert(strcmp(sqlite3_errmsg(a), initial == 1 ? "cannot change out of wal mode from within a transaction" : "cannot change into wal mode from within a transaction") == 0);
                } else {
                    mode(a, sql, targets[i] && active != 3 ? targets[i] : current);
                }
                sqlite3_free(sql);
                mode(a, "PRAGMA journal_mode", !guarded && targets[i] && active != 3 ? targets[i] : current);
                assert(sqlite3_txn_state(a,"main") == (active >= 2 ? SQLITE_TXN_WRITE : SQLITE_TXN_NONE));
                assert(sqlite3_get_autocommit(a) == (active == 0));
                if (active) run(a, "COMMIT");
                value(a, "SELECT sum(v) FROM t", active == 3 ? 13 : 11);
                assert(sqlite3_close(a) == SQLITE_OK);
            }
        }
    }
    puts("PASS 192 request, transaction and dirty-write combinations");
    return serial;
}

static unsigned numeric_requests(const char *base, unsigned serial) {
    const char *requests[] = {"0", "1", "-1", "+2", "1.5", "0x1", "1e9999", "-1e9999", "ON", "TRUE"};
    for (unsigned initial = 0; initial < 3; ++initial) {
        for (unsigned active = 0; active < 4; ++active) {
            sqlite3 *a = open_db(base, serial++, initial == 1);
            if (initial == 2) mode(a, "PRAGMA journal_mode=OFF", "off");
            const char *current = initial == 0 ? "delete" : initial == 1 ? "wal" : "off";
            if (active == 1) run(a, "BEGIN");
            if (active == 2) run(a, "BEGIN IMMEDIATE");
            if (active == 3) run(a, "BEGIN IMMEDIATE; UPDATE t SET v=v+1");
            for (unsigned i = 0; i < sizeof(requests)/sizeof(*requests); ++i) {
                for (unsigned call = 0; call < 2; ++call) {
                    char *sql = sqlite3_mprintf(call ? "PRAGMA main.journal_mode(%s)" : "PRAGMA journal_mode=%s", requests[i]);
                    mode(a, sql, current); sqlite3_free(sql);
                    assert(sqlite3_txn_state(a,"main") == (active >= 2 ? SQLITE_TXN_WRITE : SQLITE_TXN_NONE));
                    assert(sqlite3_get_autocommit(a) == (active == 0));
                }
            }
            if (active) run(a, "COMMIT");
            value(a, "SELECT sum(v) FROM t", active == 3 ? 13 : 11);
            assert(sqlite3_close(a) == SQLITE_OK);
        }
    }
    puts("PASS 12 numeric/keyword query histories with both PRAGMA syntaxes");
    return serial;
}

static unsigned off_header_lifecycle(const char *base, unsigned serial) {
    for (int wal = 0; wal < 2; ++wal) {
        for (unsigned finish = 0; finish < 5; ++finish) {
            sqlite3 *a = open_db(base, serial++, wal);
            if (!wal) mode(a, "PRAGMA journal_mode=OFF", "off");
            sqlite3_stmt *s = row(a, wal ? "PRAGMA journal_mode=OFF" : "PRAGMA journal_mode=WAL");
            assert(sqlite3_txn_state(a, "main") == SQLITE_TXN_WRITE);
            assert(sqlite3_get_autocommit(a));
            const char *target = wal ? "off" : "wal";
            assert(strcmp((const char *)sqlite3_column_text(s, 0), target) == 0);
            sqlite3 *b = peer(a);
            assert(code(b, "SELECT * FROM t") == SQLITE_BUSY);
            // OFF leaves ordinary user-write rollback undefined. This checks
            // only the protected WAL header transition, with no user writes.
            if (finish == 0) assert(sqlite3_step(s) == SQLITE_DONE);
            if (finish == 1) assert(sqlite3_reset(s) == SQLITE_OK);
            if (finish == 3) {
                run(a, "BEGIN; ROLLBACK");
                assert(sqlite3_reset(s) == SQLITE_OK);
            }
            if (finish == 4) {
                sqlite3_interrupt(a);
                assert(sqlite3_step(s) == SQLITE_INTERRUPT);
                assert(sqlite3_reset(s) == SQLITE_INTERRUPT);
            }
            assert(sqlite3_finalize(s) == SQLITE_OK);
            assert(sqlite3_txn_state(a, "main") == SQLITE_TXN_NONE);
            assert(sqlite3_get_autocommit(a));
            mode(a, "PRAGMA journal_mode", target);
            int committed_wal = finish >= 3 ? wal : !wal;
            mode(b, "PRAGMA journal_mode", committed_wal ? "wal" : "delete");
            value(a, "SELECT sum(v) FROM t", 11);
            mode(a, "PRAGMA journal_mode", committed_wal ? "wal" : finish >= 3 ? "delete" : "off");
            assert(sqlite3_close(b) == SQLITE_OK && sqlite3_close(a) == SQLITE_OK);
        }
    }
    puts("PASS 10 OFF/WAL header completion and undo histories");
    return serial;
}

static unsigned off_local_and_concurrency(const char *base, unsigned serial) {
    sqlite3 *a = open_db(base, serial++, 0);
    mode(a, "PRAGMA journal_mode=OFF", "off");
    sqlite3 *b = peer(a);
    mode(b, "PRAGMA journal_mode", "delete");
    run(a, "CREATE INDEX i ON t(v); INSERT INTO t VALUES(20); UPDATE t SET v=2 WHERE v=1; DELETE FROM t WHERE v=10; ALTER TABLE t ADD COLUMN extra; BEGIN IMMEDIATE; INSERT INTO t VALUES(30,7); COMMIT");
    value(b, "SELECT sum(v) FROM t INDEXED BY i", 52);
    sqlite3_stmt *reader = row(b, "SELECT * FROM t");
    run(a, "BEGIN IMMEDIATE; UPDATE t SET extra=9 WHERE v=2");
    assert(code(a, "COMMIT") == SQLITE_BUSY);
    assert(!sqlite3_get_autocommit(a));
    assert(sqlite3_finalize(reader) == SQLITE_OK);
    run(a, "COMMIT");
    value(b, "SELECT extra FROM t WHERE v=2", 9);
    assert(sqlite3_close(a) == SQLITE_OK);
    a = peer(b);
    mode(a, "PRAGMA journal_mode", "delete");
    value(a, "SELECT count(*) FROM t", 3);
    assert(sqlite3_close(a) == SQLITE_OK && sqlite3_close(b) == SQLITE_OK);
    puts("PASS OFF connection setting, DDL/indexes, commit exclusion and reopen");
    return serial;
}

int main(int argc, char **argv) {
    assert(argc == 2 && sqlite3_libversion_number() == 3050004);
    unsigned serial = request_matrix(argv[1], 0);
    serial = numeric_requests(argv[1], serial);
    serial = off_header_lifecycle(argv[1], serial);
    serial = off_local_and_concurrency(argv[1], serial);
    assert(serial == 215);
    return 0;
}
