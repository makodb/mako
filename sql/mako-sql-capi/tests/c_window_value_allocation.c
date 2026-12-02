#include "sqlite3.h"
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include "c_window_fixture.h"
#define printf window_append
#define puts(text) window_append("%s\n", text)

typedef struct { int allocation, failure, steps, finals, values, inverses, destroys, nonnull; } Owner;
static void destroy(void *p) { ((Owner *)p)->destroys++; }
static void step(sqlite3_context *ctx, int argc, sqlite3_value **argv) {
    (void)argc; (void)argv; Owner *o=sqlite3_user_data(ctx); o->steps++;
    if (o->failure==1) sqlite3_result_error(ctx,"step failed",-1);
    if (o->failure==2) sqlite3_interrupt(sqlite3_context_db_handle(ctx));
}
static void final(sqlite3_context *ctx) {
    ((Owner *)sqlite3_user_data(ctx))->finals++; sqlite3_result_int(ctx,42);
}
static void value(sqlite3_context *ctx) {
    Owner *o=sqlite3_user_data(ctx); o->values++;
    if (o->allocation) {
        void *p=sqlite3_aggregate_context(ctx,o->allocation==1?0:o->allocation==2?-1:16);
        o->nonnull+=p!=NULL;
    }
    sqlite3_result_int(ctx,42);
}
static void inverse(sqlite3_context *ctx, int argc, sqlite3_value **argv) {
    (void)argc; (void)argv; ((Owner *)sqlite3_user_data(ctx))->inverses++;
}
static int run_case(int argc, char **argv) {
    assert(argc==4); int window=atoi(argv[1]),allocation=atoi(argv[2]),failure=atoi(argv[3]);
    Owner o={.allocation=allocation,.failure=failure}; sqlite3 *db=NULL;sqlite3_stmt *stmt=NULL;
    assert(sqlite3_open(window_catalog,&db)==0);
    assert(sqlite3_exec(db,"DROP TABLE IF EXISTS mako_window_input; CREATE TABLE mako_window_input(x); INSERT INTO mako_window_input VALUES(1),(2),(3)",NULL,NULL,NULL)==0);
    int registration=window?sqlite3_create_window_function(db,"observe",1,SQLITE_UTF8,&o,step,final,value,inverse,destroy):sqlite3_create_function_v2(db,"observe",1,SQLITE_UTF8,&o,NULL,step,final,destroy);
    const char *sql=window?(failure==3?"SELECT observe(CASE WHEN x=2 THEN abs(-9223372036854775808) ELSE x END) OVER(ORDER BY x ROWS 1 PRECEDING) FROM mako_window_input":"SELECT observe(x) OVER(ORDER BY x ROWS 1 PRECEDING) FROM mako_window_input"):(failure==3?"SELECT observe(CASE WHEN x=2 THEN abs(-9223372036854775808) ELSE x END) FROM mako_window_input":"SELECT observe(x) FROM mako_window_input");
    if (window && failure==4) sql="SELECT observe(x) FILTER(WHERE 0) OVER(ORDER BY x ROWS 1 PRECEDING) FROM mako_window_input";
    if (window && failure==5) sql="SELECT observe(x) OVER(ORDER BY x ROWS 1 PRECEDING) FROM mako_window_input WHERE 0";
    if (window && failure==6) sql="SELECT observe(x) OVER(ORDER BY x ROWS BETWEEN 2 PRECEDING AND 1 PRECEDING) FROM mako_window_input";
    int prepare=sqlite3_prepare_v2(db,sql,-1,&stmt,NULL),terminal=prepare,rows=0;
    if (!prepare) while ((terminal=sqlite3_step(stmt))==SQLITE_ROW) { rows++; if (failure==7) break; }
    int before=o.finals,cleanup=failure==7?sqlite3_reset(stmt):sqlite3_finalize(stmt),after=o.finals;
    if (failure==7) sqlite3_finalize(stmt);
    int close=sqlite3_close(db);
    printf("{\"window\":%d,\"allocation\":%d,\"failure\":%d,\"registration\":%d,\"prepare\":%d,\"rows\":%d,\"terminal\":%d,\"cleanup\":%d,\"finals_before_cleanup\":%d,\"finals_after_cleanup\":%d,\"close\":%d,\"steps\":%d,\"finals\":%d,\"values\":%d,\"inverses\":%d,\"destroys\":%d,\"nonnull\":%d}\n",window,allocation,failure,registration,prepare,rows,terminal,cleanup,before,after,close,o.steps,o.finals,o.values,o.inverses,o.destroys,o.nonnull);
    return 0;
}

#undef puts
#undef printf
#include "c_window_value_allocation_cases.h"

int mako_sql_check_window_value_allocation(const char *catalog_name, const char *group) {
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
