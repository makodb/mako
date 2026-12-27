#include "sqlite3.h"
#include <assert.h>
#include <stdio.h>

static int failures;
static int callbacks;
static void tick(sqlite3_context *context, int count, sqlite3_value **args) {
    assert(count == 1);
    callbacks++;
    sqlite3_result_int(context, sqlite3_value_int(args[0]));
}
static void observe(const char *name, int actual, int expected) {
    int pass = actual == expected;
    failures += !pass;
    printf("{\"case\":\"%s\",\"actual\":%d,\"expected\":%d,\"pass\":%s}\n",
           name, actual, expected, pass ? "true" : "false");
    fflush(stdout);
}
static sqlite3_stmt *prepare(sqlite3 *db, const char *sql) {
    sqlite3_stmt *stmt = NULL;
    int code = sqlite3_prepare_v2(db, sql, -1, &stmt, NULL);
    if (code != SQLITE_OK) fprintf(stderr, "prepare %d: %s\n", code, sqlite3_errmsg(db));
    assert(code == SQLITE_OK && stmt != NULL);
    return stmt;
}
static void exec(sqlite3 *db, const char *sql) {
    int code = sqlite3_exec(db, sql, NULL, NULL, NULL);
    if (code != SQLITE_OK) fprintf(stderr, "exec %d: %s\n", code, sqlite3_errmsg(db));
    assert(code == SQLITE_OK);
}
int mako_sql_check_statement_lifecycle(sqlite3 *db) {
    failures = 0;
    observe("finalize_null", sqlite3_finalize(NULL), SQLITE_OK);
    observe("reset_null", sqlite3_reset(NULL), SQLITE_OK);
    exec(db, "CREATE TABLE capi_life(id INTEGER PRIMARY KEY,u INTEGER UNIQUE);"
             "INSERT INTO capi_life VALUES(1,10),(2,20)");
    sqlite3_stmt *stmt = prepare(db, "INSERT INTO capi_life VALUES(?1,?2)");
    assert(sqlite3_bind_int(stmt, 1, 1) == SQLITE_OK);
    assert(sqlite3_bind_int(stmt, 2, 30) == SQLITE_OK);
    observe("constraint_step", sqlite3_step(stmt), SQLITE_CONSTRAINT);
    exec(db, "SELECT 42");
    observe("reset_keeps_own_error", sqlite3_reset(stmt), SQLITE_CONSTRAINT);
    observe("reset_restores_error", sqlite3_errcode(db), SQLITE_CONSTRAINT);
    observe("reset_again", sqlite3_reset(stmt), SQLITE_OK);
    assert(sqlite3_bind_int(stmt, 1, 3) == SQLITE_OK);
    observe("reset_statement_reusable", sqlite3_step(stmt), SQLITE_DONE);
    observe("done_db_code", sqlite3_errcode(db), SQLITE_DONE);
    observe("reset_done", sqlite3_reset(stmt), SQLITE_OK);
    observe("finalize_reset", sqlite3_finalize(stmt), SQLITE_OK);

    stmt = prepare(db, "INSERT INTO capi_life VALUES(1,40)");
    observe("second_constraint_step", sqlite3_step(stmt), SQLITE_CONSTRAINT);
    exec(db, "SELECT 42");
    observe("finalize_keeps_own_error", sqlite3_finalize(stmt), SQLITE_CONSTRAINT);
    observe("finalize_restores_error", sqlite3_errcode(db), SQLITE_CONSTRAINT);

    assert(sqlite3_create_function_v2(db, "capi_tick", 1, SQLITE_UTF8, NULL,
                                     tick, NULL, NULL, NULL) == SQLITE_OK);
    for (int reset = 0; reset < 2; ++reset) {
        callbacks = 0;
        stmt = prepare(db, "SELECT capi_tick(id) FROM capi_life");
        observe(reset ? "read_reset_first_row" : "read_finalize_first_row", sqlite3_step(stmt), SQLITE_ROW);
        assert(sqlite3_column_int(stmt, 0) == 1);
        observe(reset ? "row_reset_db_code" : "row_finalize_db_code", sqlite3_errcode(db), SQLITE_ROW);
        if (reset) {
            observe("reset_does_not_evaluate_unread_rows", sqlite3_reset(stmt), SQLITE_OK);
            observe("reset_callback_count", callbacks, 1);
            observe("reset_read_reusable", sqlite3_step(stmt), SQLITE_ROW);
        }
        observe(reset ? "finalize_reset_read" : "finalize_does_not_evaluate_unread_rows", sqlite3_finalize(stmt), SQLITE_OK);
        observe(reset ? "finalize_reset_callback_count" : "finalize_callback_count", callbacks, reset ? 2 : 1);
    }

    stmt = prepare(db, "INSERT INTO capi_life VALUES(4,40),(5,50) RETURNING id");
    observe("returning_first_row", sqlite3_step(stmt), SQLITE_ROW);
    observe("finalize_returning", sqlite3_finalize(stmt), SQLITE_OK);
    stmt = prepare(db, "SELECT count(*) FROM capi_life");
    assert(sqlite3_step(stmt) == SQLITE_ROW);
    observe("returning_all_writes_committed", sqlite3_column_int(stmt, 0), 5);
    observe("finalize_count", sqlite3_finalize(stmt), SQLITE_OK);
    exec(db, "DROP TABLE capi_life");
    return failures != 0;
}
