#include "sqlite3.h"
#include <stdarg.h>
#include <stdio.h>
#include <string.h>
#include <assert.h>

#include "c_aggregate_registration_cases.h"
static unsigned observed;
static int failures;
static void observe(const char *format, ...) {
    char text[2048]; va_list args; va_start(args,format);
    int n=vsnprintf(text,sizeof text,format,args); va_end(args);
    assert(n>=2 && (size_t)n<sizeof text);
    assert(observed<sizeof expected_registration/sizeof expected_registration[0]);
    int pass=!strcmp(text,expected_registration[observed++]);
    failures+=!pass;
    fwrite(text,1,(size_t)n-2,stdout);
    fprintf(stdout,",\"pass\":%d}\n",pass); fflush(stdout);
    if (!pass) fprintf(stderr,"expected %sactual %s",expected_registration[observed-1],text);
}
#define printf observe

typedef struct { int destroyed, steps, finals; } Owner;
static void destroy(void *p) { ((Owner *)p)->destroyed++; }
static void step(sqlite3_context *ctx, int argc, sqlite3_value **args) {
    (void)argc; (void)args;
    ((Owner *)sqlite3_user_data(ctx))->steps++;
}
static void final(sqlite3_context *ctx) {
    ((Owner *)sqlite3_user_data(ctx))->finals++;
    sqlite3_result_int(ctx, 42);
}
static void scalar(sqlite3_context *ctx, int argc, sqlite3_value **args) {
    (void)argc; (void)args; sqlite3_result_int(ctx, 17);
}
static void registration(const char *catalog_name) {
    for (int mode=0; mode<11; mode++) {
        sqlite3 *db=NULL; Owner owner={0}; char name[257]; memset(name,'f',sizeof name); name[sizeof name-1]=0;
        assert(sqlite3_open(catalog_name,&db)==0);
        int argc=mode==5?1000:mode==6?1001:mode==7?-2:1;
        if (mode!=9) name[mode==8?255:mode==10?0:3]=0;
        int rc=sqlite3_create_function_v2(db,name,argc,SQLITE_UTF8,&owner,
            mode==3||mode==4?scalar:NULL,mode==2?NULL:step,mode==1||mode==3?NULL:final,destroy);
        int before=owner.destroyed;
        int close=sqlite3_close(db);
        printf("{\"case\":\"registration_%d\",\"rc\":%d,\"before_close\":%d,\"after_close\":%d,\"close\":%d}\n",mode,rc,before,owner.destroyed,close);
    }
}
static void flags(const char *catalog_name) {
    for (int mode=0; mode<8; mode++) {
        sqlite3 *db=NULL; sqlite3_stmt *stmt=NULL; Owner owner={0};
        int flags=(mode&1?SQLITE_DETERMINISTIC:0)|(mode&2?SQLITE_DIRECTONLY:0)|(mode&4?SQLITE_INNOCUOUS:0);
        assert(sqlite3_open(catalog_name,&db)==0);
        int rc=sqlite3_create_function_v2(db,"agg_flags",-1,SQLITE_UTF8|flags,&owner,NULL,step,final,destroy);
        int prepare=sqlite3_prepare_v2(db,"PRAGMA function_list",-1,&stmt,NULL); int actual=-1,kind=-1,arity=-2;
        if (!prepare) while (sqlite3_step(stmt)==SQLITE_ROW) {
            const unsigned char *s=sqlite3_column_text(stmt,0);
            if (s&&!strcmp((const char *)s,"agg_flags")) {
                actual=sqlite3_column_int(stmt,5); arity=sqlite3_column_int(stmt,4);
                kind=strcmp((const char *)sqlite3_column_text(stmt,2),"a");
            }
        }
        sqlite3_finalize(stmt);
        assert(sqlite3_exec(db, "DROP VIEW IF EXISTS v; DROP TABLE IF EXISTS t; CREATE TABLE t(x); INSERT INTO t VALUES(1),(2),(3); CREATE VIEW v AS SELECT agg_flags(x) AS total FROM t", NULL, NULL, NULL)==0);
        int direct=sqlite3_exec(db,"SELECT agg_flags(1) FROM t",NULL,NULL,NULL);
        int direct_steps=owner.steps, direct_finals=owner.finals;
        int view=sqlite3_exec(db,"SELECT * FROM v",NULL,NULL,NULL);
        int trusted_off=sqlite3_exec(db,"PRAGMA trusted_schema=OFF",NULL,NULL,NULL);
        int untrusted=sqlite3_exec(db,"SELECT * FROM v",NULL,NULL,NULL);
        sqlite3_close(db);
        printf("{\"case\":\"access_%d\",\"direct\":%d,\"steps\":%d,\"finals\":%d,\"view\":%d,\"trusted_off\":%d,\"untrusted\":%d}\n",mode,direct,direct_steps,direct_finals,view,trusted_off,untrusted);
        printf("{\"case\":\"flags_%d\",\"rc\":%d,\"prepare\":%d,\"flags\":%d,\"arity\":%d,\"kind\":%d,\"destroyed\":%d}\n",mode,rc,prepare,actual,arity,kind,owner.destroyed);
    }
}
#undef printf
int mako_sql_check_aggregate_registration(const char *catalog_name) {
    observed=0; failures=0;
    registration(catalog_name); flags(catalog_name);
    assert(observed==27);
    return failures!=0;
}
