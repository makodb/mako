#include "sqlite3.h"
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>

#include "c_window_fixture.h"
#define printf window_append
#define puts(text) window_append("%s\n", text)

typedef struct { sqlite3 *observer; int fail, finals, prepare, step, cleanup, count; } Owner;
static void step(sqlite3_context *ctx, int argc, sqlite3_value **argv) {
    assert(argc == 1);
    sqlite3_int64 *sum = sqlite3_aggregate_context(ctx, sizeof(*sum)); assert(sum);
    *sum += sqlite3_value_int64(argv[0]);
}
static void value(sqlite3_context *ctx) {
    sqlite3_int64 *sum = sqlite3_aggregate_context(ctx, 0);
    sqlite3_result_int64(ctx, sum ? *sum : 0);
}
static void inverse(sqlite3_context *ctx, int argc, sqlite3_value **argv) {
    assert(argc == 1);
    sqlite3_int64 *sum = sqlite3_aggregate_context(ctx, 0); assert(sum);
    *sum -= sqlite3_value_int64(argv[0]);
}
static void final(sqlite3_context *ctx) {
    Owner *o = sqlite3_user_data(ctx); o->finals++;
    sqlite3_stmt *stmt = NULL;
    o->prepare = sqlite3_prepare_v2(o->observer, "SELECT count(*) FROM mako_window_result", -1, &stmt, NULL);
    o->step = o->prepare ? o->prepare : sqlite3_step(stmt);
    o->count = o->step == SQLITE_ROW ? sqlite3_column_int(stmt, 0) : -1;
    o->cleanup = sqlite3_finalize(stmt);
    if (o->fail) sqlite3_result_error_nomem(ctx);
    else value(ctx);
}
static int run_case(int argc, char **argv) {
    assert(argc == 5);
    int returning = atoi(argv[2]), transaction = atoi(argv[3]), fail = atoi(argv[4]);
    sqlite3 *db = NULL, *observer = NULL; sqlite3_stmt *stmt = NULL;
    assert(sqlite3_open(window_catalog, &db) == 0);
    assert(sqlite3_exec(db, "DROP TABLE IF EXISTS mako_window_source; DROP TABLE IF EXISTS mako_window_result; DROP TABLE IF EXISTS mako_window_effects; CREATE TABLE mako_window_source(x); INSERT INTO mako_window_source VALUES(1),(2),(3); CREATE TABLE mako_window_result(v)", NULL, NULL, NULL) == 0);
    assert(sqlite3_open(window_catalog, &observer) == 0);
    Owner o = {.observer = observer, .fail = fail, .count = -1};
    assert(sqlite3_create_window_function(db, "observe", 1, SQLITE_UTF8, &o, step, final, value, inverse, NULL) == 0);
    if (transaction) assert(sqlite3_exec(db, "BEGIN; INSERT INTO mako_window_result VALUES(100)", NULL, NULL, NULL) == 0);
    const char *sql = returning ? "INSERT INTO mako_window_result SELECT observe(x) OVER(ORDER BY x ROWS 1 PRECEDING) FROM mako_window_source RETURNING v" : "INSERT INTO mako_window_result SELECT observe(x) OVER(ORDER BY x ROWS 1 PRECEDING) FROM mako_window_source";
    int prepare = sqlite3_prepare_v2(db, sql, -1, &stmt, NULL);
    int terminal = prepare ? prepare : sqlite3_step(stmt);
    int cleanup = returning ? sqlite3_reset(stmt) : sqlite3_finalize(stmt);
    if (returning) sqlite3_finalize(stmt);
    int automatic = sqlite3_get_autocommit(db);
    assert(sqlite3_prepare_v2(db, "SELECT count(*) FROM mako_window_result", -1, &stmt, NULL) == 0);
    assert(sqlite3_step(stmt) == SQLITE_ROW); int retained = sqlite3_column_int(stmt, 0);
    assert(sqlite3_finalize(stmt) == 0);
    int end = automatic ? 0 : sqlite3_exec(db, "ROLLBACK", NULL, NULL, NULL);
    int close_observer = sqlite3_close(observer), close = sqlite3_close(db);
    printf("{\"returning\":%d,\"transaction\":%d,\"failure\":%d,\"prepare\":%d,\"terminal\":%d,\"cleanup\":%d,\"automatic\":%d,\"retained\":%d,\"end\":%d,\"close\":%d,\"observer_close\":%d,\"finals\":%d,\"observer_prepare\":%d,\"observer_step\":%d,\"observer_cleanup\":%d,\"visible_during_final\":%d}\n",returning,transaction,fail,prepare,terminal,cleanup,automatic,retained,end,close,close_observer,o.finals,o.prepare,o.step,o.cleanup,o.count);
    return 0;
}

#undef puts
#undef printf
#include "c_window_commit_visibility_cases.h"

int mako_sql_check_window_commit_visibility(const char *catalog_name, const char *group) {
    window_catalog = catalog_name;
    unsigned selected = 0;
    int failures = 0;
    for (unsigned i = 0; i < sizeof window_cases / sizeof window_cases[0]; i++) {
        const WindowFixtureCase *c = &window_cases[i];
        if (strcmp(group, c->group)) continue;
        selected++;
        window_observation_size = 0;
        window_observation[0] = 0;
        char *args[8] = {"window-fixture", NULL, NULL, NULL, NULL, NULL, NULL, NULL};
        for (int j = 1; j < c->argc; j++) args[j] = (char *)c->args[j - 1];
        int rc = run_case(c->argc, args);
        failures += window_check(c->name, c->expected, rc);
    }
    assert(selected > 0);
    return failures != 0;
}
