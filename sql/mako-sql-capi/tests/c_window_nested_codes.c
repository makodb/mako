#include "sqlite3.h"
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>

static int extended_results;

#include "c_window_fixture.h"
#define printf window_append
#define puts(text) window_append("%s\n", text)

typedef struct {
    sqlite3 *db;
    int phase, sequence, codes[32], steps, finals, values, inverses, policy, propagate;
} Owner;

static int write_effect(sqlite3_context *ctx, int phase) {
    Owner *o = sqlite3_user_data(ctx);
    if (o->phase != phase || o->sequence) return 0;
    assert(o->sequence < 32);
    char sql[128];
    const char *policies[] = {"ABORT", "FAIL", "ROLLBACK"};
    snprintf(sql, sizeof sql, "INSERT OR %s INTO mako_window_effects VALUES(%d,1),(%d,1)", policies[o->policy], phase, phase);
    /* Keep the nested operation in primary-code mode; inspect the caller's
       extended result policy separately. */
    sqlite3_extended_result_codes(o->db, 0);
    int code = sqlite3_exec(o->db, sql, NULL, NULL, NULL);
    sqlite3_extended_result_codes(o->db, extended_results);
    o->codes[o->sequence++] = code;
    if (o->propagate && code != SQLITE_OK) {
        sqlite3_result_error(ctx, "nested write failed", -1);
        return 1;
    }
    return 0;
}

static void step(sqlite3_context *ctx, int argc, sqlite3_value **argv) {
    assert(argc == 1);
    Owner *o = sqlite3_user_data(ctx); o->steps++;
    sqlite3_int64 *sum = sqlite3_aggregate_context(ctx, sizeof(*sum)); assert(sum);
    *sum += sqlite3_value_int64(argv[0]);
    write_effect(ctx, 1);
}

static void result(sqlite3_context *ctx) {
    sqlite3_int64 *sum = sqlite3_aggregate_context(ctx, 0);
    sqlite3_result_int64(ctx, sum ? *sum : 0);
}

static void final(sqlite3_context *ctx) {
    ((Owner *)sqlite3_user_data(ctx))->finals++;
    if (!write_effect(ctx, 2)) result(ctx);
}

static void value(sqlite3_context *ctx) {
    ((Owner *)sqlite3_user_data(ctx))->values++;
    if (!write_effect(ctx, 3)) result(ctx);
}

static void inverse(sqlite3_context *ctx, int argc, sqlite3_value **argv) {
    assert(argc == 1);
    ((Owner *)sqlite3_user_data(ctx))->inverses++;
    sqlite3_int64 *sum = sqlite3_aggregate_context(ctx, 0); assert(sum);
    *sum -= sqlite3_value_int64(argv[0]);
    write_effect(ctx, 4);
}

static int run_case(int argc, char **argv) {
    assert(argc == 7);
    extended_results = atoi(argv[6]);
    int policy = atoi(argv[4]), propagate = atoi(argv[5]);
    int phase = atoi(argv[1]), shape = atoi(argv[2]), explicit_transaction = atoi(argv[3]);
    sqlite3 *db = NULL; sqlite3_stmt *stmt = NULL;
    assert(sqlite3_open(window_catalog, &db) == 0);
    assert(sqlite3_exec(db, "DROP TABLE IF EXISTS mako_window_source; DROP TABLE IF EXISTS mako_window_result; DROP TABLE IF EXISTS mako_window_effects; CREATE TABLE mako_window_source(x); INSERT INTO mako_window_source VALUES(1),(2),(3); CREATE TABLE mako_window_result(v); CREATE TABLE mako_window_effects(phase,seq UNIQUE)", NULL, NULL, NULL) == 0);
    if (explicit_transaction) assert(sqlite3_exec(db, "BEGIN; INSERT INTO mako_window_result VALUES(100)", NULL, NULL, NULL) == 0);
    Owner o = {.db = db, .phase = phase, .policy = policy, .propagate = propagate};
    assert(sqlite3_create_window_function(db, "observe", 1, SQLITE_UTF8, &o, step, final, value, inverse, NULL) == 0);
    const char *queries[] = {
        "SELECT observe(x) OVER(ORDER BY x ROWS 1 PRECEDING) FROM mako_window_source",
        "INSERT INTO mako_window_result SELECT observe(x) OVER(ORDER BY x ROWS 1 PRECEDING) FROM mako_window_source",
        "INSERT INTO mako_window_result SELECT observe(x) OVER(ORDER BY x ROWS 1 PRECEDING) FROM mako_window_source RETURNING v",
        "SELECT observe(x) FROM mako_window_source",
    };
    sqlite3_extended_result_codes(db, extended_results);
    int prepare = sqlite3_prepare_v2(db, queries[shape], -1, &stmt, NULL), terminal = prepare, rows = 0;
    sqlite3_int64 row_sum = 0;
    if (!prepare) while ((terminal = sqlite3_step(stmt)) == SQLITE_ROW) {
        rows++; row_sum += sqlite3_column_int64(stmt, 0);
        if (shape == 2) break;
    }
    printf("{\"stage\":\"step\",\"extended_results\":%d,\"code\":%d,\"extended_code\":%d}\n",extended_results,sqlite3_errcode(db),sqlite3_extended_errcode(db));
    int cleanup = shape == 2 ? sqlite3_reset(stmt) : sqlite3_finalize(stmt);
    if (shape == 2) sqlite3_finalize(stmt);
    printf("{\"stage\":\"cleanup\",\"extended_results\":%d,\"code\":%d,\"extended_code\":%d}\n",extended_results,sqlite3_errcode(db),sqlite3_extended_errcode(db));
    int automatic = sqlite3_get_autocommit(db);
    stmt = NULL;
    int check_prepare = sqlite3_prepare_v2(db, "SELECT count(*),coalesce(sum(phase),0),coalesce(sum(seq),0),(SELECT count(*) FROM mako_window_result),(SELECT coalesce(sum(v),0) FROM mako_window_result) FROM mako_window_effects", -1, &stmt, NULL);
    int check_step = check_prepare ? check_prepare : sqlite3_step(stmt);
    sqlite3_int64 observed[5] = {-1,-1,-1,-1,-1};
    if (check_step == SQLITE_ROW) for (int i = 0; i < 5; i++) observed[i] = sqlite3_column_int64(stmt, i);
    int check_cleanup = sqlite3_finalize(stmt);
    int end = automatic ? SQLITE_OK : sqlite3_exec(db, "ROLLBACK", NULL, NULL, NULL);
    int close = sqlite3_close(db);
    printf("{\"phase\":%d,\"shape\":%d,\"transaction\":%d,\"prepare\":%d,\"terminal\":%d,\"rows\":%d,\"row_sum\":%lld,\"cleanup\":%d,\"automatic\":%d,\"check_prepare\":%d,\"check_step\":%d,\"observed\":[",phase,shape,explicit_transaction,prepare,terminal,rows,(long long)row_sum,cleanup,automatic,check_prepare,check_step);
    for (int i = 0; i < 5; i++) printf("%s%lld",i?",":"",(long long)observed[i]);
    printf("],\"check_cleanup\":%d,\"end\":%d,\"close\":%d,\"steps\":%d,\"finals\":%d,\"values\":%d,\"inverses\":%d,\"nested_codes\":[",check_cleanup,end,close,o.steps,o.finals,o.values,o.inverses);
    for (int i = 0; i < o.sequence; i++) printf("%s%d",i?",":"",o.codes[i]);
    puts("]}");
    return 0;
}

#undef puts
#undef printf
#include "c_window_nested_codes_cases.h"

int mako_sql_check_window_nested_codes(const char *catalog_name, const char *group) {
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
