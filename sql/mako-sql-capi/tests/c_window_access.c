#include "sqlite3.h"
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>

#include "c_window_fixture.h"
#define printf window_append
#define puts(text) window_append("%s\n", text)

typedef struct { int steps, finals, values, inverses; } Owner;
static void step(sqlite3_context *ctx,int argc,sqlite3_value **argv) {
    assert(argc==1); (void)argv;
    Owner *o=sqlite3_user_data(ctx); o->steps++;
    void *state=sqlite3_aggregate_context(ctx,8); assert(state);
}
static void final(sqlite3_context *ctx) { ((Owner *)sqlite3_user_data(ctx))->finals++; sqlite3_result_int(ctx,1); }
static void value(sqlite3_context *ctx) { ((Owner *)sqlite3_user_data(ctx))->values++; sqlite3_result_int(ctx,1); }
static void inverse(sqlite3_context *ctx,int argc,sqlite3_value **argv) {
    assert(argc==1); (void)argv; ((Owner *)sqlite3_user_data(ctx))->inverses++;
}
static int run_case(int argc, char **argv) {
    assert(argc==4); int flags=atoi(argv[1]),trusted=atoi(argv[2]),origin=atoi(argv[3]);
    sqlite3 *db=NULL; sqlite3_stmt *stmt=NULL; Owner o={0};
    assert(sqlite3_open(window_catalog,&db)==0);
    assert(sqlite3_exec(db,"DROP VIEW IF EXISTS main.mako_window_view; DROP VIEW IF EXISTS temp.mako_window_view; DROP TRIGGER IF EXISTS main.mako_window_trigger; DROP TRIGGER IF EXISTS temp.mako_window_trigger; DROP TABLE IF EXISTS mako_window_input; DROP TABLE IF EXISTS mako_window_result; DROP TABLE IF EXISTS mako_window_source; CREATE TABLE mako_window_input(x); INSERT INTO mako_window_input VALUES(1),(2),(3); CREATE TABLE mako_window_result(y); CREATE TABLE mako_window_source(z)",NULL,NULL,NULL)==0);
    int mask=SQLITE_UTF8 | (flags&1?SQLITE_DIRECTONLY:0) | (flags&2?SQLITE_INNOCUOUS:0) | (flags&4?SQLITE_DETERMINISTIC:0);
    int registration=sqlite3_create_window_function(db,"observe",1,mask,&o,step,final,value,inverse,NULL);
    assert(registration==0);
    assert(sqlite3_exec(db,trusted?"PRAGMA trusted_schema=ON":"PRAGMA trusted_schema=OFF",NULL,NULL,NULL)==0);
    const char *definitions[]={
        "SELECT 1",
        "CREATE VIEW mako_window_view AS SELECT observe(x) OVER(ORDER BY x ROWS 1 PRECEDING) AS y FROM mako_window_input",
        "CREATE TEMP VIEW mako_window_view AS SELECT observe(x) OVER(ORDER BY x ROWS 1 PRECEDING) AS y FROM mako_window_input",
        "CREATE TRIGGER mako_window_trigger AFTER INSERT ON mako_window_source BEGIN INSERT INTO mako_window_result SELECT observe(x) OVER(ORDER BY x ROWS 1 PRECEDING) FROM mako_window_input; END",
        "CREATE TEMP TRIGGER mako_window_trigger AFTER INSERT ON mako_window_source BEGIN INSERT INTO mako_window_result SELECT observe(x) OVER(ORDER BY x ROWS 1 PRECEDING) FROM mako_window_input; END",
        "CREATE VIEW mako_window_view AS WITH q AS (SELECT observe(x) OVER(ORDER BY x ROWS 1 PRECEDING) AS y FROM mako_window_input) SELECT y FROM q",
        "CREATE VIEW mako_window_view AS SELECT observe(x) OVER w AS y FROM mako_window_input WINDOW w AS(ORDER BY x ROWS 1 PRECEDING)",
        "CREATE VIEW mako_window_view AS SELECT observe(x) FILTER(WHERE 0) OVER(ORDER BY x ROWS 1 PRECEDING) AS y FROM mako_window_input",
    };
    int definition=sqlite3_exec(db,definitions[origin],NULL,NULL,NULL);
    const char *query=origin==0?"SELECT observe(x) OVER(ORDER BY x ROWS 1 PRECEDING) FROM mako_window_input":origin==3||origin==4?"INSERT INTO mako_window_source VALUES(1)":"SELECT y FROM mako_window_view";
    int prepare=sqlite3_prepare_v2(db,query,-1,&stmt,NULL),terminal=prepare,rows=0,sum=0;
    if (!prepare) while((terminal=sqlite3_step(stmt))==SQLITE_ROW) {rows++; sum+=sqlite3_column_int(stmt,0);}
    int cleanup=sqlite3_finalize(stmt);
    assert(sqlite3_prepare_v2(db,"SELECT count(*) FROM mako_window_result",-1,&stmt,NULL)==0); assert(sqlite3_step(stmt)==SQLITE_ROW);
    int writes=sqlite3_column_int(stmt,0); assert(sqlite3_finalize(stmt)==0);
    assert(sqlite3_prepare_v2(db,"SELECT type='w',narg,flags FROM pragma_function_list WHERE name='observe'",-1,&stmt,NULL)==0);
    assert(sqlite3_step(stmt)==SQLITE_ROW); int window=sqlite3_column_int(stmt,0),arity=sqlite3_column_int(stmt,1),metadata=sqlite3_column_int(stmt,2);
    assert(sqlite3_finalize(stmt)==0); int close=sqlite3_close(db);
    printf("{\"flags\":%d,\"trusted\":%d,\"origin\":%d,\"registration\":%d,\"definition\":%d,\"prepare\":%d,\"terminal\":%d,\"rows\":%d,\"sum\":%d,\"writes\":%d,\"cleanup\":%d,\"close\":%d,\"window\":%d,\"arity\":%d,\"metadata\":%d,\"steps\":%d,\"finals\":%d,\"values\":%d,\"inverses\":%d}\n",flags,trusted,origin,registration,definition,prepare,terminal,rows,sum,writes,cleanup,close,window,arity,metadata,o.steps,o.finals,o.values,o.inverses);
    return 0;
}

#undef puts
#undef printf
#include "c_window_access_cases.h"

int mako_sql_check_window_access(const char *catalog_name, const char *group) {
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
