/* Pinned SQLite oracle for writes after a completed source keeps a cursor. */
#include <assert.h>
#include <stdio.h>
#include "sqlite3.h"
static void exec(sqlite3 *db, const char *sql) {
    int rc = sqlite3_exec(db, sql, 0, 0, 0);
    if (rc) fprintf(stderr, "%s: %s (%d)\n", sql, sqlite3_errmsg(db), rc);
    assert(rc == SQLITE_OK);
}
static sqlite3_stmt *prepare(sqlite3 *db, const char *sql) {
    sqlite3_stmt *s = 0;
    assert(sqlite3_prepare_v2(db, sql, -1, &s, 0) == SQLITE_OK);
    return s;
}
static void stale(const char *path) {
    sqlite3 *db = 0, *other = 0;
    assert(sqlite3_open(path, &db) == SQLITE_OK);
    sqlite3_extended_result_codes(db, 1);
    exec(db, "PRAGMA journal_mode=WAL; CREATE TABLE t(id INTEGER PRIMARY KEY,v); INSERT INTO t VALUES(1,10),(2,20)");
    assert(sqlite3_open(path, &other) == SQLITE_OK);
    for (int commit = 0; commit < 2; commit++) {
        for (int restore = 0; restore < 2; restore++) {
            exec(db, "UPDATE t SET v=20 WHERE id=2; BEGIN; UPDATE t SET v=11 WHERE id=1");
            sqlite3_stmt *s = prepare(db, "SELECT id,v FROM t ORDER BY id");
            assert(sqlite3_step(s) == SQLITE_ROW);
            exec(db, commit ? "COMMIT" : "ROLLBACK");
            exec(other, "UPDATE t SET v=21 WHERE id=2");
            if (restore) exec(other, "UPDATE t SET v=20 WHERE id=2");
            exec(db, "BEGIN; SAVEPOINT next");
            assert(sqlite3_exec(db, "UPDATE t SET v=99 WHERE id=999", 0, 0, 0) == SQLITE_BUSY_SNAPSHOT);
            assert(!sqlite3_get_autocommit(db));
            sqlite3_stmt *check = prepare(db, "SELECT v FROM t WHERE id=2");
            assert(sqlite3_step(check) == SQLITE_ROW);
            assert(sqlite3_column_int(check, 0) == 20);
            assert(sqlite3_finalize(check) == SQLITE_OK);
            exec(db, "ROLLBACK TO next; ROLLBACK");
            assert(sqlite3_step(s) == SQLITE_ROW);
            assert(sqlite3_column_int(s, 1) == 20);
            assert(sqlite3_step(s) == SQLITE_DONE);
            assert(sqlite3_finalize(s) == SQLITE_OK);
            exec(db, "UPDATE t SET v=22 WHERE id=2");
            printf("PASS stale commit=%d restore=%d\n", commit, restore);
        }
    }
    assert(sqlite3_close(other) == SQLITE_OK);
    assert(sqlite3_close(db) == SQLITE_OK);
}
static void schema(void) {
    sqlite3 *db = 0;
    assert(sqlite3_open(":memory:", &db) == SQLITE_OK);
    sqlite3_extended_result_codes(db, 1);
    exec(db, "CREATE TABLE t(id INTEGER PRIMARY KEY); INSERT INTO t VALUES(1),(2); BEGIN");
    sqlite3_stmt *s = prepare(db, "SELECT id FROM t ORDER BY id");
    assert(sqlite3_step(s) == SQLITE_ROW);
    exec(db, "COMMIT");
    for (int i = 0; i < 3; i++) {
        char sql[256];
        snprintf(sql, sizeof(sql), "CREATE TABLE x%d(v); INSERT INTO x%d VALUES(%d)", i, i, i);
        exec(db, sql);
    }
    exec(db, "BEGIN; SAVEPOINT next; CREATE TABLE discarded(v); ROLLBACK TO next");
    assert(sqlite3_step(s) == SQLITE_ABORT_ROLLBACK);
    assert(sqlite3_reset(s) == SQLITE_ABORT_ROLLBACK);
    assert(sqlite3_finalize(s) == SQLITE_OK);
    exec(db, "COMMIT");
    assert(sqlite3_close(db) == SQLITE_OK);
    puts("PASS repeated schema successors and schema rollback");
}
int main(int argc, char **argv) {
    assert(argc == 2);
    assert(sqlite3_libversion_number() == 3050004);
    for (int commit = 0; commit < 2; commit++) {
        for (int write = 0; write < 2; write++) {
            for (int explicit = 0; explicit < 2; explicit++) {
                for (int access = 0; access < 3; access++) {
                    sqlite3 *db = 0;
                    assert(sqlite3_open(":memory:", &db) == SQLITE_OK);
                    exec(db, "CREATE TABLE t(id INTEGER PRIMARY KEY,k INTEGER,v INTEGER);"
                             "CREATE INDEX ix ON t(k); INSERT INTO t VALUES(1,1,10),(2,2,20),(3,3,30)");
                    exec(db, "BEGIN");
                    if (write) exec(db, "UPDATE t SET v=11 WHERE id=1");
                    sqlite3_stmt *s = prepare(db, access == 0 ? "SELECT id,v FROM t ORDER BY id" :
                        access == 1 ? "SELECT id,v FROM t INDEXED BY ix ORDER BY k" :
                        "SELECT id,v FROM t ORDER BY id+0");
                    assert(sqlite3_step(s) == SQLITE_ROW);
                    assert(sqlite3_column_int(s, 0) == 1);
                    assert(sqlite3_column_int(s, 1) == (write ? 11 : 10));
                    exec(db, commit ? "COMMIT" : "ROLLBACK");
                    assert(sqlite3_get_autocommit(db));
                    if (explicit) exec(db, "BEGIN; SAVEPOINT next");
                    exec(db, "UPDATE t SET v=21 WHERE id=2");
                    assert(sqlite3_step(s) == SQLITE_ROW);
                    assert(sqlite3_column_int(s, 0) == 2);
                    assert(sqlite3_column_int(s, 1) == (access == 2 ? 20 : 21));
                    if (explicit) {
                        exec(db, "ROLLBACK TO next; UPDATE t SET v=31 WHERE id=3; COMMIT");
                    } else {
                        exec(db, "UPDATE t SET v=31 WHERE id=3");
                    }
                    assert(sqlite3_step(s) == SQLITE_ROW);
                    assert(sqlite3_column_int(s, 0) == 3);
                    assert(sqlite3_column_int(s, 1) == (access == 2 ? 30 : 31));
                    assert(sqlite3_step(s) == SQLITE_DONE);
                    assert(sqlite3_finalize(s) == SQLITE_OK);
                    s = prepare(db, "SELECT v FROM t ORDER BY id");
                    assert(sqlite3_step(s) == SQLITE_ROW);
                    assert(sqlite3_column_int(s, 0) == (commit && write ? 11 : 10));
                    assert(sqlite3_step(s) == SQLITE_ROW);
                    assert(sqlite3_column_int(s, 0) == (explicit ? 20 : 21));
                    assert(sqlite3_step(s) == SQLITE_ROW);
                    assert(sqlite3_column_int(s, 0) == 31);
                    assert(sqlite3_finalize(s) == SQLITE_OK);
                    assert(sqlite3_close(db) == SQLITE_OK);
                    printf("PASS commit=%d write=%d explicit=%d access=%d\n", commit, write, explicit, access);
                }
            }
        }
    }
    stale(argv[1]);
    schema();
    printf("SQLite %s %s\n", sqlite3_libversion(), sqlite3_sourceid());
}
