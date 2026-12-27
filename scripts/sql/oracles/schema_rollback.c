/* Pinned SQLite oracle for open cursors across schema and row rollback. */
#include <assert.h>
#include <stdio.h>
#include "sqlite3.h"
static void exec(sqlite3 *db, const char *sql) {
    int rc = sqlite3_exec(db, sql, NULL, NULL, NULL);
    if (rc != SQLITE_OK) fprintf(stderr, "%s: %s (%d)\n", sql, sqlite3_errmsg(db), rc);
    assert(rc == SQLITE_OK);
}
static sqlite3_stmt *prepare(sqlite3 *db, const char *sql) {
    sqlite3_stmt *stmt = NULL;
    assert(sqlite3_prepare_v2(db, sql, -1, &stmt, NULL) == SQLITE_OK);
    return stmt;
}
int main(void) {
    assert(sqlite3_libversion_number() == 3050004);
    for (int schema = 0; schema < 3; ++schema) {
        for (int savepoint = 0; savepoint < 2; ++savepoint) {
            for (int access = 0; access < 3; ++access) {
                sqlite3 *db = NULL;
                assert(sqlite3_open(":memory:", &db) == SQLITE_OK);
                sqlite3_extended_result_codes(db, 1);
                exec(db, "CREATE TABLE t(id INTEGER PRIMARY KEY,v INTEGER); CREATE INDEX ix ON t(v); INSERT INTO t VALUES(1,10),(2,20),(3,30)");
                exec(db, "BEGIN; UPDATE t SET v=11 WHERE id=1");
                if (schema == 2) exec(db, "CREATE TABLE other(x)");
                exec(db, "SAVEPOINT s; UPDATE t SET v=21 WHERE id=2");
                if (schema == 1) exec(db, "CREATE TABLE other(x)");
                const char *query = access == 0 ? "SELECT id,v FROM t ORDER BY id" :
                    access == 1 ? "SELECT id,v FROM t INDEXED BY ix ORDER BY v" :
                    "SELECT id,v FROM t ORDER BY id+0";
                sqlite3_stmt *reader = prepare(db, query);
                assert(sqlite3_step(reader) == SQLITE_ROW);
                assert(sqlite3_column_int(reader, 0) == 1);
                assert(sqlite3_column_int(reader, 1) == 11);
                exec(db, savepoint ? "ROLLBACK TO s" : "ROLLBACK");
                assert(sqlite3_get_autocommit(db) == !savepoint);
                int rc = sqlite3_step(reader);
                if (schema && access != 2) {
                    assert(rc == SQLITE_ABORT_ROLLBACK);
                    assert(sqlite3_reset(reader) == SQLITE_ABORT_ROLLBACK);
                } else {
                    assert(rc == SQLITE_ROW);
                    assert(sqlite3_column_int(reader, 0) == 2);
                    assert(sqlite3_column_int(reader, 1) == (access == 2 ? 21 : 20));
                    assert(sqlite3_step(reader) == SQLITE_ROW);
                    assert(sqlite3_column_int(reader, 0) == 3);
                    assert(sqlite3_step(reader) == SQLITE_DONE);
                    assert(sqlite3_reset(reader) == SQLITE_OK);
                }
                assert(sqlite3_finalize(reader) == SQLITE_OK);
                sqlite3_stmt *fresh = prepare(db, "SELECT id,v FROM t ORDER BY id");
                assert(sqlite3_step(fresh) == SQLITE_ROW);
                assert(sqlite3_column_int(fresh, 1) == (savepoint ? 11 : 10));
                assert(sqlite3_step(fresh) == SQLITE_ROW);
                assert(sqlite3_column_int(fresh, 1) == 20);
                assert(sqlite3_finalize(fresh) == SQLITE_OK);
                if (savepoint) exec(db, "COMMIT");
                assert(sqlite3_close(db) == SQLITE_OK);
                printf("PASS schema=%d savepoint=%d access=%d\n", schema, savepoint, access);
            }
        }
    }
    printf("SQLite %s %s\n", sqlite3_libversion(), sqlite3_sourceid());
}
