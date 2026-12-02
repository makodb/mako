#include "sqlite3.h"
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>

#include "c_window_fixture.h"
#define printf window_append
#define puts(text) window_append("%s\n", text)

typedef struct { sqlite3 *db; sqlite3_stmt *inner; int mode, calls, prepare, step, reset, final; } Owner;
static void add(sqlite3_context *ctx, int argc, sqlite3_value **argv) {
    assert(argc == 1);
    Owner *o = sqlite3_user_data(ctx);
    sqlite3_int64 *sum = sqlite3_aggregate_context(ctx, sizeof(*sum)); assert(sum);
    *sum += sqlite3_value_int64(argv[0]);
    if (o->calls++ == 0) {
        o->prepare = sqlite3_prepare_v2(o->db, "INSERT INTO mako_window_effects VALUES(10),(20) RETURNING x", -1, &o->inner, NULL);
        o->step = o->prepare ? o->prepare : sqlite3_step(o->inner);
        if (o->mode == 2) sqlite3_result_error(ctx, "outer failure", -1);
    }
}
static void val(sqlite3_context *ctx) {
    sqlite3_int64 *sum = sqlite3_aggregate_context(ctx, 0);
    sqlite3_result_int64(ctx, sum ? *sum : 0);
}
static void inv(sqlite3_context *ctx, int argc, sqlite3_value **argv) {
    assert(argc == 1);
    sqlite3_int64 *sum = sqlite3_aggregate_context(ctx, 0); assert(sum);
    *sum -= sqlite3_value_int64(argv[0]);
}
static void finish(sqlite3_context *ctx) {
    Owner *o = sqlite3_user_data(ctx); o->final++;
    if (o->mode == 1 && o->inner) {
        o->reset = sqlite3_reset(o->inner);
        sqlite3_finalize(o->inner); o->inner = NULL;
    }
    val(ctx);
}
static int count(sqlite3 *db, const char *sql) {
    sqlite3_stmt *s = NULL; int rc = sqlite3_prepare_v2(db, sql, -1, &s, NULL);
    int n = rc ? -rc : (sqlite3_step(s) == SQLITE_ROW ? sqlite3_column_int(s, 0) : -999);
    sqlite3_finalize(s); return n;
}
static int run_case(int argc, char **argv) {
    assert(argc == 4);
    int transaction = atoi(argv[1]), mode = atoi(argv[2]), returning = atoi(argv[3]);
    sqlite3 *db = NULL; sqlite3_stmt *outer = NULL;
    assert(sqlite3_open(window_catalog, &db) == 0);
    assert(sqlite3_exec(db, "DROP TABLE IF EXISTS mako_window_source; DROP TABLE IF EXISTS mako_window_result; DROP TABLE IF EXISTS mako_window_effects; CREATE TABLE mako_window_source(x); INSERT INTO mako_window_source VALUES(1),(2),(3); CREATE TABLE mako_window_result(x); CREATE TABLE mako_window_effects(x)", NULL, NULL, NULL) == 0);
    if (transaction) assert(sqlite3_exec(db, "BEGIN; INSERT INTO mako_window_result VALUES(100)", NULL, NULL, NULL) == 0);
    Owner o = {.db=db, .mode=mode, .reset=-1};
    assert(sqlite3_create_window_function(db,"observe",1,SQLITE_UTF8,&o,add,finish,val,inv,NULL) == 0);
    const char *sql = returning ? "INSERT INTO mako_window_result SELECT observe(x) OVER(ORDER BY x ROWS 1 PRECEDING) FROM mako_window_source RETURNING x" : "INSERT INTO mako_window_result SELECT observe(x) OVER(ORDER BY x ROWS 1 PRECEDING) FROM mako_window_source";
    int prepare = sqlite3_prepare_v2(db,sql,-1,&outer,NULL), terminal = prepare;
    if (!prepare) terminal=sqlite3_step(outer);
    int outer_reset=sqlite3_reset(outer), outer_final=sqlite3_finalize(outer);
    int before=count(db,"SELECT count(*) FROM mako_window_result"), effects_before=count(db,"SELECT count(*) FROM mako_window_effects");
    if (o.inner) { o.reset=sqlite3_reset(o.inner); sqlite3_finalize(o.inner); }
    int after=count(db,"SELECT count(*) FROM mako_window_result"), effects_after=count(db,"SELECT count(*) FROM mako_window_effects");
    int automatic=sqlite3_get_autocommit(db);
    int end=automatic ? 0 : sqlite3_exec(db,"COMMIT",NULL,NULL,NULL);
    int close=sqlite3_close(db);
    printf("{\"transaction\":%d,\"mode\":%d,\"returning\":%d,\"prepare\":%d,\"terminal\":%d,\"outer_reset\":%d,\"outer_final\":%d,\"inner_prepare\":%d,\"inner_step\":%d,\"inner_reset\":%d,\"finals\":%d,\"before\":%d,\"effects_before\":%d,\"after\":%d,\"effects_after\":%d,\"automatic\":%d,\"end\":%d,\"close\":%d}\n",transaction,mode,returning,prepare,terminal,outer_reset,outer_final,o.prepare,o.step,o.reset,o.final,before,effects_before,after,effects_after,automatic,end,close);
    return 0;
}

#undef puts
#undef printf
#include "c_window_retained_writer_cases.h"

int mako_sql_check_window_retained_writer(const char *catalog_name, const char *group) {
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
