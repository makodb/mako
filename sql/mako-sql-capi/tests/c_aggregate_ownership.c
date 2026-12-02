/* Shared with the pinned SQLite oracle and the production Mako C consumer. */
#include "sqlite3.h"
#include <assert.h>
#include <stdio.h>
#include <string.h>

typedef struct { int value; int destroyed; } Payload;
static int failures;
static void observe(const char *name, int actual, int expected) {
    int pass = actual == expected;
    failures += !pass;
    printf("{\"name\":\"%s\",\"actual\":%d,\"expected\":%d,\"pass\":%d}\n",
           name, actual, expected, pass);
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
static void destroy(void *context) { ((Payload *)context)->destroyed++; }
static int install(sqlite3 *db, const char *name, Payload *payload) {
    return sqlite3_create_function_v2(db, name, 0, SQLITE_UTF8, payload,
                                      NULL, aggregate_step, aggregate_final, destroy);
}
static int value(sqlite3 *db, const char *sql) {
    sqlite3_stmt *statement = NULL;
    int rc = sqlite3_prepare_v2(db, sql, -1, &statement, NULL);
    if (rc != SQLITE_OK) return -1000 - rc;
    rc = sqlite3_step(statement);
    int result = rc == SQLITE_ROW ? sqlite3_column_int(statement, 0) : -2000 - rc;
    sqlite3_finalize(statement);
    return result;
}
int mako_sql_check_aggregate_ownership(const char *name) {
    failures = 0;
    sqlite3 *left = NULL, *right = NULL;
    Payload first = {11, 0}, second = {22, 0};
    assert(sqlite3_open(name, &left) == SQLITE_OK);
    assert(sqlite3_open(name, &right) == SQLITE_OK);
    assert(install(left, "same_name", &first) == SQLITE_OK);
    observe("first_before_other_registration", value(left, "SELECT same_name()"), 11);
    assert(install(right, "same_name", &second) == SQLITE_OK);
    observe("other_registration_preserves_first_owner", first.destroyed, 0);
    observe("first_connection_keeps_its_callback", value(left, "SELECT same_name()"), 11);
    observe("second_connection_uses_its_callback", value(right, "SELECT same_name()"), 22);
    assert(sqlite3_close(right) == SQLITE_OK);
    observe("second_close_releases_second_owner", second.destroyed, 1);
    assert(sqlite3_close(left) == SQLITE_OK);
    observe("first_close_releases_first_owner", first.destroyed, 1);

    sqlite3 *zombie = NULL;
    Payload retained = {31, 0};
    assert(sqlite3_open(name, &zombie) == SQLITE_OK);
    assert(install(zombie, "retained_function", &retained) == SQLITE_OK);
    sqlite3_stmt *statement = NULL;
    assert(sqlite3_prepare_v2(zombie, "SELECT retained_function()", -1, &statement, NULL) == SQLITE_OK);
    assert(sqlite3_close_v2(zombie) == SQLITE_OK);
    observe("zombie_close_retains_callback", retained.destroyed, 0);
    observe("zombie_statement_step", sqlite3_step(statement), SQLITE_ROW);
    observe("zombie_statement_value", sqlite3_column_int(statement, 0), 31);
    assert(sqlite3_finalize(statement) == SQLITE_OK);
    observe("last_statement_releases_callback", retained.destroyed, 1);

    sqlite3 *active = NULL;
    Payload original = {41, 0}, replacement = {42, 0};
    assert(sqlite3_open(name, &active) == SQLITE_OK);
    assert(install(active, "active_function", &original) == SQLITE_OK);
    assert(sqlite3_prepare_v2(active, "SELECT active_function() UNION ALL SELECT active_function()",
                              -1, &statement, NULL) == SQLITE_OK);
    assert(sqlite3_step(statement) == SQLITE_ROW);
    observe("active_statement_first_value", sqlite3_column_int(statement, 0), 41);
    observe("active_replacement_is_busy", install(active, "active_function", &replacement), SQLITE_BUSY);
    observe("refused_replacement_keeps_original_owner", original.destroyed, 0);
    observe("refused_replacement_releases_new_owner", replacement.destroyed, 1);
    observe("active_statement_next_row", sqlite3_step(statement), SQLITE_ROW);
    observe("active_statement_keeps_original_value", sqlite3_column_int(statement, 0), 41);
    assert(sqlite3_finalize(statement) == SQLITE_OK);
    assert(sqlite3_close(active) == SQLITE_OK);
    observe("active_close_releases_original_once", original.destroyed, 1);
    observe("replacement_released_exactly_once", replacement.destroyed, 1);

    sqlite3 *deleted = NULL;
    Payload removed = {51, 0};
    assert(sqlite3_open(name, &deleted) == SQLITE_OK);
    assert(install(deleted, "deleted_function", &removed) == SQLITE_OK);
    observe("unregister_succeeds", sqlite3_create_function_v2(deleted, "deleted_function", 0,
            SQLITE_UTF8, NULL, NULL, NULL, NULL, NULL), SQLITE_OK);
    observe("unregister_releases_owner", removed.destroyed, 1);
    observe("unregistered_function_is_absent", sqlite3_prepare_v2(deleted,
            "SELECT deleted_function()", -1, &statement, NULL), SQLITE_ERROR);
    if (statement) sqlite3_finalize(statement);
    assert(sqlite3_close(deleted) == SQLITE_OK);
    observe("unregistered_owner_released_once", removed.destroyed, 1);

    sqlite3 *many = NULL;
    Payload owners[40] = {{0}};
    assert(sqlite3_open(name, &many) == SQLITE_OK);
    int accepted = 0;
    for (int i = 0; i < 40; ++i) {
        char name[32];
        snprintf(name, sizeof(name), "many_function_%d", i);
        owners[i].value = i;
        accepted += install(many, name, &owners[i]) == SQLITE_OK;
    }
    observe("forty_registrations_succeed", accepted, 40);
    observe("fortieth_callback_executes", value(many, "SELECT many_function_39()"), 39);
    assert(sqlite3_close(many) == SQLITE_OK);
    int destroyed = 0;
    for (int i = 0; i < 40; ++i) destroyed += owners[i].destroyed;
    observe("all_registration_owners_released", destroyed, 40);
    return failures != 0;
}
