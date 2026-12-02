#include "sqlite3.h"
#include <assert.h>
#include <stdio.h>

static int failures;
static void observe(const char *name, int actual, int expected) {
    int pass = actual == expected;
    failures += !pass;
    printf("{\"case\":\"%s\",\"actual\":%d,\"expected\":%d,\"pass\":%s}\n",
           name, actual, expected, pass ? "true" : "false");
    fflush(stdout);
}
static void exec(sqlite3 *db, const char *sql) {
    int code = sqlite3_exec(db, sql, NULL, NULL, NULL);
    if (code != SQLITE_OK) fprintf(stderr, "exec %d: %s\n", code, sqlite3_errmsg(db));
    assert(code == SQLITE_OK);
}
static sqlite3_stmt *prepare(sqlite3 *db, const char *sql) {
    sqlite3_stmt *statement = NULL;
    assert(sqlite3_prepare_v2(db, sql, -1, &statement, NULL) == SQLITE_OK);
    assert(statement != NULL);
    return statement;
}
int mako_sql_check_busy_cleanup(sqlite3 *owner, sqlite3 *blocked) {
    failures = 0;
    exec(owner, "PRAGMA journal_mode=WAL; CREATE TABLE capi_busy(v); INSERT INTO capi_busy VALUES(0)");
    for (int reset = 0; reset < 2; ++reset) {
        exec(owner, "BEGIN IMMEDIATE");
        sqlite3_stmt *statement = prepare(blocked, "UPDATE capi_busy SET v=v+1");
        observe(reset ? "reset_initial_busy" : "finalize_initial_busy", sqlite3_step(statement), SQLITE_BUSY);
        exec(owner, "ROLLBACK");
        observe(reset ? "reset_remembers_busy" : "finalize_remembers_busy",
                reset ? sqlite3_reset(statement) : sqlite3_finalize(statement), SQLITE_BUSY);
        sqlite3_stmt *read = prepare(owner, "SELECT v FROM capi_busy");
        assert(sqlite3_step(read) == SQLITE_ROW);
        observe(reset ? "reset_does_not_retry_write" : "finalize_does_not_retry_write",
                sqlite3_column_int(read, 0), 0);
        assert(sqlite3_finalize(read) == SQLITE_OK);
        if (reset) {
            observe("explicit_retry_after_reset", sqlite3_step(statement), SQLITE_DONE);
            observe("explicit_retry_finalizes", sqlite3_finalize(statement), SQLITE_OK);
            read = prepare(owner, "SELECT v FROM capi_busy");
            assert(sqlite3_step(read) == SQLITE_ROW);
            observe("explicit_retry_once", sqlite3_column_int(read, 0), 1);
            assert(sqlite3_finalize(read) == SQLITE_OK);
        }
        exec(owner, "UPDATE capi_busy SET v=0");
    }
    exec(owner, "DROP TABLE capi_busy");
    return failures != 0;
}
