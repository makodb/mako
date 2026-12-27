#include "sqlite3.h"
#include <assert.h>
#include <stdio.h>

typedef struct { int value; int destroyed; } Payload;
static int failures;
static void observe(const char *name, int actual, int expected) {
    int pass = actual == expected;
    failures += !pass;
    printf("{\"name\":\"%s\",\"actual\":%d,\"expected\":%d,\"pass\":%d}\n", name, actual, expected, pass);
}
static void scalar(sqlite3_context *ctx, int argc, sqlite3_value **argv) {
    (void)argv;
    Payload *p = sqlite3_user_data(ctx);
    sqlite3_result_int(ctx, p->value + argc);
}
static void destroy(void *data) { ((Payload *)data)->destroyed++; }
static int install(sqlite3 *db, const char *name, int argc, Payload *p) {
    return sqlite3_create_function_v2(db, name, argc, SQLITE_UTF8, p, scalar, NULL, NULL, destroy);
}
static int result(sqlite3 *db, const char *sql) {
    sqlite3_stmt *s = NULL;
    int rc = sqlite3_prepare_v2(db, sql, -1, &s, NULL);
    int value = -999;
    if (rc == SQLITE_OK && sqlite3_step(s) == SQLITE_ROW) value = sqlite3_column_int(s, 0);
    sqlite3_finalize(s);
    return value;
}
static int remove_arity(sqlite3 *db, int argc) {
    return sqlite3_create_function_v2(db, "probe", argc, SQLITE_UTF8, NULL, NULL, NULL, NULL, NULL);
}
int mako_sql_check_function_overloads(const char *catalog_name) {
    failures = 0;
    sqlite3 *db = NULL;
    Payload zero = {10,0}, one = {20,0}, many = {100,0}, two = {30,0}, next_one = {40,0}, three = {50,0}, refused = {60,0};
    assert(sqlite3_open(catalog_name, &db) == SQLITE_OK);
    assert(install(db, "probe", 0, &zero) == SQLITE_OK);
    observe("add_one_result", install(db, "PrObE", 1, &one), SQLITE_OK);
    observe("add_one_keeps_zero_owner", zero.destroyed, 0);
    observe("zero_survives_one", result(db, "SELECT probe()"), 10);
    observe("one_argument", result(db, "SELECT PROBE(9)"), 21);
    observe("add_variadic_result", install(db, "probe", -1, &many), SQLITE_OK);
    observe("variadic_keeps_zero_owner", zero.destroyed, 0);
    observe("variadic_keeps_one_owner", one.destroyed, 0);
    observe("exact_zero_precedes_variadic", result(db, "SELECT probe()"), 10);
    observe("exact_one_precedes_variadic", result(db, "SELECT probe(9)"), 21);
    observe("variadic_two", result(db, "SELECT probe(9,8)"), 102);
    observe("add_two_result", install(db, "probe", 2, &two), SQLITE_OK);
    observe("exact_two_keeps_variadic_owner", many.destroyed, 0);
    observe("exact_two_precedes_variadic", result(db, "SELECT probe(9,8)"), 32);
    observe("variadic_three", result(db, "SELECT probe(9,8,7)"), 103);
    observe("replace_one_result", install(db, "PROBE", 1, &next_one), SQLITE_OK);
    observe("replace_one_retires_old_one", one.destroyed, 1);
    observe("replace_one_keeps_two", two.destroyed, 0);
    observe("replace_one_keeps_variadic", many.destroyed, 0);
    observe("replace_one_value", result(db, "SELECT probe(9)"), 41);
    observe("remove_zero_result", remove_arity(db, 0), SQLITE_OK);
    observe("remove_zero_retires_zero", zero.destroyed, 1);
    observe("removed_zero_blocks_variadic", result(db, "SELECT probe()"), -999);
    sqlite3_stmt *active = NULL;
    int rc = sqlite3_prepare_v2(db, "SELECT probe(9)", -1, &active, NULL);
    observe("active_one_prepare", rc, SQLITE_OK);
    if (rc == SQLITE_OK) observe("active_one_step", sqlite3_step(active), SQLITE_ROW);
    else observe("active_one_step", -999, SQLITE_ROW);
    observe("active_add_new_arity", install(db, "probe", 3, &three), SQLITE_OK);
    observe("active_replace_same_arity", install(db, "probe", 1, &refused), SQLITE_BUSY);
    observe("active_refusal_releases_new_owner", refused.destroyed, 1);
    observe("active_refusal_keeps_old_owner", next_one.destroyed, 0);
    observe("active_remove_missing_arity", remove_arity(db, 4), SQLITE_OK);
    sqlite3_finalize(active);
    observe("new_three_value", result(db, "SELECT probe(1,2,3)"), 53);
    observe("remove_one_result", remove_arity(db, 1), SQLITE_OK);
    observe("remove_one_retires_one", next_one.destroyed, 1);
    observe("removed_one_blocks_variadic", result(db, "SELECT probe(9)"), -999);
    observe("remove_variadic_result", remove_arity(db, -1), SQLITE_OK);
    observe("remove_variadic_retires_owner", many.destroyed, 1);
    observe("removed_variadic_zero_missing", result(db, "SELECT probe()"), -999);
    observe("remove_variadic_keeps_two", result(db, "SELECT probe(9,8)"), 32);
    observe("remove_variadic_keeps_three", result(db, "SELECT probe(1,2,3)"), 53);
    observe("close_result", sqlite3_close(db), SQLITE_OK);
    observe("close_two_destructor_once", two.destroyed, 1);
    observe("close_three_destructor_once", three.destroyed, 1);
    observe("close_zero_destructor_once", zero.destroyed, 1);
    observe("close_one_destructor_once", one.destroyed, 1);
    observe("close_next_one_destructor_once", next_one.destroyed, 1);
    observe("close_variadic_destructor_once", many.destroyed, 1);
    observe("close_refused_destructor_once", refused.destroyed, 1);
    return failures ? 1 : 0;
}
