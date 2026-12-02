#include "sqlite3.h"
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>

#include "c_window_fixture.h"
#define printf window_append
#define puts(text) window_append("%s\n", text)

typedef struct { int fail, steps, finals, values, inverses; } Owner;
static void step(sqlite3_context *ctx, int argc, sqlite3_value **argv) {
    assert(argc == 1);
    Owner *o = sqlite3_user_data(ctx); o->steps++;
    sqlite3_int64 *sum = sqlite3_aggregate_context(ctx, sizeof(*sum));
    if (!sum) { sqlite3_result_error_nomem(ctx); return; }
    *sum += sqlite3_value_int64(argv[0]);
}
static void value(sqlite3_context *ctx) {
    Owner *o = sqlite3_user_data(ctx); o->values++;
    sqlite3_int64 *sum = sqlite3_aggregate_context(ctx, 0);
    sqlite3_result_int64(ctx, sum ? *sum : 0);
}
static void inverse(sqlite3_context *ctx, int argc, sqlite3_value **argv) {
    assert(argc == 1);
    Owner *o = sqlite3_user_data(ctx); o->inverses++;
    sqlite3_int64 *sum = sqlite3_aggregate_context(ctx, 0);
    assert(sum); *sum -= sqlite3_value_int64(argv[0]);
}
static void final(sqlite3_context *ctx) {
    Owner *o = sqlite3_user_data(ctx); o->finals++;
    if (o->fail) sqlite3_result_error_nomem(ctx);
    else {
        sqlite3_int64 *sum = sqlite3_aggregate_context(ctx, 0);
        sqlite3_result_int64(ctx, sum ? *sum : 0);
    }
}
static int run_case(int argc, char **argv) {
    assert(argc == 4);
    int shape = atoi(argv[1]), transaction = atoi(argv[2]), failure = atoi(argv[3]);
    sqlite3 *db = NULL; sqlite3_stmt *stmt = NULL;
    Owner o = {.fail = failure};
    assert(sqlite3_open(window_catalog, &db) == 0);
    assert(sqlite3_exec(db, "DROP TABLE IF EXISTS mako_window_source; DROP TABLE IF EXISTS mako_window_result; CREATE TABLE mako_window_source(x); INSERT INTO mako_window_source VALUES(1),(2),(3); CREATE TABLE mako_window_result(v)", NULL, NULL, NULL) == 0);
    if (transaction) assert(sqlite3_exec(db, "BEGIN; INSERT INTO mako_window_result VALUES(100)", NULL, NULL, NULL) == 0);
    assert(sqlite3_create_window_function(db, "observe", 1, SQLITE_UTF8, &o, step, final, value, inverse, NULL) == 0);
    const char *queries[] = {
        "INSERT INTO mako_window_result SELECT observe(x) OVER(ORDER BY x ROWS 1 PRECEDING) FROM mako_window_source",
        "INSERT INTO mako_window_result SELECT observe(x) OVER(ORDER BY x ROWS 1 PRECEDING) FROM mako_window_source LIMIT 1",
        "INSERT INTO mako_window_result SELECT observe(x) OVER(ORDER BY x ROWS 1 PRECEDING) FROM mako_window_source RETURNING v",
        "INSERT INTO mako_window_result SELECT observe(x) OVER(PARTITION BY x%2 ORDER BY x ROWS 1 PRECEDING) FROM mako_window_source",
    };
    int prepare = sqlite3_prepare_v2(db, queries[shape], -1, &stmt, NULL), terminal = prepare, rows = 0;
    if (!prepare) while ((terminal = sqlite3_step(stmt)) == SQLITE_ROW) rows++;
    int cleanup = sqlite3_finalize(stmt), automatic = sqlite3_get_autocommit(db);
    stmt = NULL;
    int check_prepare = sqlite3_prepare_v2(db, "SELECT count(*), coalesce(sum(v),-1) FROM mako_window_result", -1, &stmt, NULL);
    int check_step = check_prepare ? check_prepare : sqlite3_step(stmt);
    sqlite3_int64 count = check_step == SQLITE_ROW ? sqlite3_column_int64(stmt,0) : -1;
    sqlite3_int64 sum = check_step == SQLITE_ROW ? sqlite3_column_int64(stmt,1) : -1;
    int check_cleanup = sqlite3_finalize(stmt);
    int end = automatic ? SQLITE_OK : sqlite3_exec(db, "ROLLBACK", NULL, NULL, NULL);
    int close = sqlite3_close(db);
    printf("{\"shape\":%d,\"transaction\":%d,\"failure\":%d,\"prepare\":%d,\"terminal\":%d,\"rows\":%d,\"cleanup\":%d,\"automatic\":%d,\"check_prepare\":%d,\"check_step\":%d,\"count\":%lld,\"sum\":%lld,\"check_cleanup\":%d,\"end\":%d,\"close\":%d,\"steps\":%d,\"values\":%d,\"inverses\":%d,\"finals\":%d}\n",
        shape,transaction,failure,prepare,terminal,rows,cleanup,automatic,check_prepare,check_step,(long long)count,(long long)sum,check_cleanup,end,close,o.steps,o.values,o.inverses,o.finals);
    return 0;
}

#undef puts
#undef printf
#include "c_window_writes_cases.h"

int mako_sql_check_window_writes(const char *catalog_name, const char *group) {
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
