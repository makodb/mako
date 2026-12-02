/* Shared with the pinned SQLite oracle and the production Mako C consumer. */
#include "sqlite3.h"
#include <assert.h>
#include <stdio.h>

typedef struct { int value; int destroyed; } Payload;
static int failures;
static void observe(const char *name, int actual, int expected) {
    int pass = actual == expected;
    failures += !pass;
    printf("{\"name\":\"%s\",\"actual\":%d,\"expected\":%d,\"pass\":%d}\n", name, actual, expected, pass);
    fflush(stdout);
}
static void scalar(sqlite3_context *context, int argc, sqlite3_value **argv) {
    (void)argc; (void)argv;
    Payload *payload = sqlite3_user_data(context);
    sqlite3_result_int(context, payload->value);
}
static void aggregate_step(sqlite3_context *context, int argc, sqlite3_value **argv) {
    (void)context; (void)argc; (void)argv;
}
static void aggregate_final(sqlite3_context *context) { scalar(context, 0, NULL); }
static void destroy(void *data) { ((Payload *)data)->destroyed++; }
static int install(sqlite3 *db, Payload *payload) {
    return sqlite3_create_function_v2(db, "selected", 0, SQLITE_UTF8, payload, NULL, aggregate_step, aggregate_final, destroy);
}
static Payload reentrant_next = {77, 0};
static int reentrant_code;
static void replace_self(sqlite3_context *context, int argc, sqlite3_value **argv) {
    (void)argc; (void)argv;
    reentrant_code = sqlite3_create_function_v2(sqlite3_context_db_handle(context),
        "replace_self", 0, SQLITE_UTF8, &reentrant_next, NULL, aggregate_step, aggregate_final, destroy);
    sqlite3_result_int(context, ((Payload *)sqlite3_user_data(context))->value);
}
static void replace_self_final(sqlite3_context *context) { replace_self(context, 0, NULL); }
int mako_sql_check_aggregate_replacement(const char *catalog_name) {
    failures = 0;
    reentrant_next.destroyed = 0;
    reentrant_code = 0;
    for (int mode = 0; mode < 4; ++mode) {
        sqlite3 *db = NULL;
        sqlite3_stmt *statement = NULL;
        Payload first = {11, 0}, second = {22, 0};
        assert(sqlite3_open(catalog_name, &db) == SQLITE_OK);
        assert(install(db, &first) == SQLITE_OK);
        assert(sqlite3_prepare_v2(db, "SELECT selected()", -1, &statement, NULL) == SQLITE_OK);
        if (mode == 1 || mode == 2) {
            assert(sqlite3_step(statement) == SQLITE_ROW);
            assert(sqlite3_step(statement) == SQLITE_DONE);
        }
        char name[80];
        int code = mode == 3 ? sqlite3_create_function_v2(db, "selected", 0, SQLITE_UTF8,
                    NULL, NULL, NULL, NULL, NULL) : install(db, &second);
        snprintf(name, sizeof(name), "mode%d_registration_result", mode);
        observe(name, code, SQLITE_OK);
        snprintf(name, sizeof(name), "mode%d_old_destructor_runs_during_registration", mode);
        observe(name, first.destroyed, 1);
        if (mode == 1) assert(sqlite3_reset(statement) == SQLITE_OK);
        code = sqlite3_step(statement);
        snprintf(name, sizeof(name), "mode%d_next_step_result", mode);
        observe(name, code, mode == 3 ? SQLITE_ERROR : SQLITE_ROW);
        if (mode != 3) {
            snprintf(name, sizeof(name), "mode%d_next_step_value", mode);
            observe(name, code == SQLITE_ROW ? sqlite3_column_int(statement, 0) : -1, 22);
        }
        snprintf(name, sizeof(name), "mode%d_old_destructor_after_step", mode);
        observe(name, first.destroyed, 1);
        sqlite3_finalize(statement);
        assert(sqlite3_close(db) == SQLITE_OK);
        snprintf(name, sizeof(name), "mode%d_new_destructor_after_close", mode);
        observe(name, second.destroyed, mode == 3 ? 0 : 1);
    }
    sqlite3 *db = NULL;
    sqlite3_stmt *statement = NULL;
    Payload running = {66, 0};
    assert(sqlite3_open(catalog_name, &db) == SQLITE_OK);
    assert(sqlite3_create_function_v2(db, "replace_self", 0, SQLITE_UTF8, &running,
        NULL, aggregate_step, replace_self_final, destroy) == SQLITE_OK);
    assert(sqlite3_prepare_v2(db, "SELECT replace_self()", -1, &statement, NULL) == SQLITE_OK);
    assert(sqlite3_step(statement) == SQLITE_ROW);
    observe("replacement_inside_first_callback_is_busy", reentrant_code, SQLITE_BUSY);
    observe("reentrant_refusal_releases_new_owner", reentrant_next.destroyed, 1);
    observe("reentrant_refusal_preserves_running_owner", running.destroyed, 0);
    observe("reentrant_callback_keeps_value", sqlite3_column_int(statement, 0), 66);
    assert(sqlite3_finalize(statement) == SQLITE_OK);
    assert(sqlite3_close(db) == SQLITE_OK);
    observe("reentrant_original_released_on_close", running.destroyed, 1);
    observe("reentrant_replacement_released_once", reentrant_next.destroyed, 1);

    assert(sqlite3_open(catalog_name, &db) == SQLITE_OK);
    assert(sqlite3_exec(db, "CREATE TABLE step_restart_probe(v)", NULL, NULL, NULL) == SQLITE_OK);
    assert(sqlite3_prepare_v2(db, "INSERT INTO step_restart_probe VALUES(?1)", -1, &statement, NULL) == SQLITE_OK);
    assert(sqlite3_bind_int(statement, 1, 4) == SQLITE_OK);
    observe("first_insert_done", sqlite3_step(statement), SQLITE_DONE);
    observe("explicit_next_step_restarts_insert", sqlite3_step(statement), SQLITE_DONE);
    observe("insert_run_count", sqlite3_stmt_status(statement, SQLITE_STMTSTATUS_RUN, 0), 2);
    assert(sqlite3_finalize(statement) == SQLITE_OK);
    assert(sqlite3_prepare_v2(db, "SELECT count(*) FROM step_restart_probe WHERE v=4", -1, &statement, NULL) == SQLITE_OK);
    assert(sqlite3_step(statement) == SQLITE_ROW);
    observe("restarted_insert_retains_bindings", sqlite3_column_int(statement, 0), 2);
    assert(sqlite3_finalize(statement) == SQLITE_OK);
    assert(sqlite3_close(db) == SQLITE_OK);
    return failures != 0;
}
