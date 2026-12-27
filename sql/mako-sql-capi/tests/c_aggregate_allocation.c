#include "sqlite3.h"
#include <stdarg.h>
#include <string.h>
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include "c_aggregate_allocation_cases.h"
static unsigned observed;
static int failures;
static void observe(const char *format, ...) {
    char text[2048]; va_list args; va_start(args,format);
    int n=vsnprintf(text,sizeof text,format,args); va_end(args);
    assert(n>=2 && (size_t)n<sizeof text);
    assert(observed<sizeof expected_allocation/sizeof expected_allocation[0]);
    int pass=!strcmp(text,expected_allocation[observed++]); failures+=!pass;
    fwrite(text,1,(size_t)n-2,stdout);
    fprintf(stdout,",\"pass\":%d}\n",pass); fflush(stdout);
    if (!pass) fprintf(stderr,"expected %sactual %s",expected_allocation[observed-1],text);
}
#define printf observe

typedef struct { int allocation, failure, steps, finals, values, inverses, destroys, nonnull; } Owner;
static void destroy(void *p) { ((Owner *)p)->destroys++; }
static void step(sqlite3_context *ctx, int argc, sqlite3_value **argv) {
    (void)argc; (void)argv; Owner *o=sqlite3_user_data(ctx); o->steps++;
    if (o->allocation) {
        void *p=sqlite3_aggregate_context(ctx,o->allocation==1?0:o->allocation==2?-1:16);
        o->nonnull+=p!=NULL;
    }
    if (o->failure==1) sqlite3_result_error(ctx,"step failed",-1);
    if (o->failure==2) sqlite3_interrupt(sqlite3_context_db_handle(ctx));
}
static void final(sqlite3_context *ctx) {
    ((Owner *)sqlite3_user_data(ctx))->finals++; sqlite3_result_int(ctx,42);
}
static void value(sqlite3_context *ctx) {
    ((Owner *)sqlite3_user_data(ctx))->values++; sqlite3_result_int(ctx,42);
}
static void inverse(sqlite3_context *ctx, int argc, sqlite3_value **argv) {
    (void)argc; (void)argv; ((Owner *)sqlite3_user_data(ctx))->inverses++;
}
static int allocation_case(const char *catalog_name,int allocation,int failure) {
    int window=0;
    Owner o={.allocation=allocation,.failure=failure}; sqlite3 *db=NULL;sqlite3_stmt *stmt=NULL;
    assert(sqlite3_open(catalog_name,&db)==0);
    assert(sqlite3_exec(db,"DROP TABLE IF EXISTS t; CREATE TABLE t(x); INSERT INTO t VALUES(1),(2),(3)",NULL,NULL,NULL)==0);
    int registration=window?sqlite3_create_window_function(db,"observe",1,SQLITE_UTF8,&o,step,final,value,inverse,destroy):sqlite3_create_function_v2(db,"observe",1,SQLITE_UTF8,&o,NULL,step,final,destroy);
    const char *sql=window?(failure==3?"SELECT observe(CASE WHEN x=2 THEN abs(-9223372036854775808) ELSE x END) OVER(ORDER BY x ROWS 1 PRECEDING) FROM t":"SELECT observe(x) OVER(ORDER BY x ROWS 1 PRECEDING) FROM t"):(failure==3?"SELECT observe(CASE WHEN x=2 THEN abs(-9223372036854775808) ELSE x END) FROM t":"SELECT observe(x) FROM t");
    int prepare=sqlite3_prepare_v2(db,sql,-1,&stmt,NULL),terminal=prepare,rows=0;
    if (!prepare) while ((terminal=sqlite3_step(stmt))==SQLITE_ROW) rows++;
    int before=o.finals,cleanup=sqlite3_finalize(stmt),after=o.finals,close=sqlite3_close(db);
    printf("{\"window\":%d,\"allocation\":%d,\"failure\":%d,\"registration\":%d,\"prepare\":%d,\"rows\":%d,\"terminal\":%d,\"cleanup\":%d,\"finals_before_cleanup\":%d,\"finals_after_cleanup\":%d,\"close\":%d,\"steps\":%d,\"finals\":%d,\"values\":%d,\"inverses\":%d,\"destroys\":%d,\"nonnull\":%d}\n",window,allocation,failure,registration,prepare,rows,terminal,cleanup,before,after,close,o.steps,o.finals,o.values,o.inverses,o.destroys,o.nonnull);
    return 0;
}

#undef printf
int mako_sql_check_aggregate_allocation(const char *catalog_name) {
    observed=0; failures=0;
    for (int allocation=0;allocation<4;allocation++)
        for (int failure=0;failure<4;failure++)
            if (allocation_case(catalog_name,allocation,failure)) return 2;
    assert(observed==16);
    return failures!=0;
}
