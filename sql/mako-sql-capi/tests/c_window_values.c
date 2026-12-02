#include "sqlite3.h"
#include <assert.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

#include "c_window_fixture.h"
#define printf window_append
#define puts(text) window_append("%s\n", text)

typedef struct { int steps, finals, values, inverses, destroyed; } Owner;
typedef struct { int type, size; sqlite3_int64 integer; double real; unsigned char bytes[64]; } State;
static void destroy(void *p) { ((Owner *)p)->destroyed++; }
static void step(sqlite3_context *ctx,int argc,sqlite3_value **argv) {
    assert(argc==1);
    Owner *owner=sqlite3_user_data(ctx); owner->steps++;
    State *s=sqlite3_aggregate_context(ctx,sizeof *s); assert(s);
    assert((uintptr_t)s % _Alignof(State)==0);
    s->type=sqlite3_value_type(argv[0]);
    if (s->type==SQLITE_INTEGER) s->integer=sqlite3_value_int64(argv[0]);
    else if (s->type==SQLITE_FLOAT) s->real=sqlite3_value_double(argv[0]);
    else if (s->type==SQLITE_TEXT || s->type==SQLITE_BLOB) {
        const void *data=s->type==SQLITE_TEXT?(const void *)sqlite3_value_text(argv[0]):sqlite3_value_blob(argv[0]);
        s->size=sqlite3_value_bytes(argv[0]); assert(s->size>=0 && s->size<=(int)sizeof s->bytes);
        if (s->size) memcpy(s->bytes,data,(size_t)s->size);
    }
    /* A successful xStep's result is discarded, including owned strings. */
    sqlite3_result_text(ctx,"discarded",-1,SQLITE_TRANSIENT);
}
static void result(sqlite3_context *ctx) {
    State *s=sqlite3_aggregate_context(ctx,0);
    if (!s || s->type==SQLITE_NULL) sqlite3_result_null(ctx);
    else if (s->type==SQLITE_INTEGER) sqlite3_result_int64(ctx,s->integer);
    else if (s->type==SQLITE_FLOAT) sqlite3_result_double(ctx,s->real);
    else if (s->type==SQLITE_TEXT) sqlite3_result_text(ctx,(const char *)s->bytes,s->size,SQLITE_TRANSIENT);
    else if (s->type==SQLITE_BLOB) sqlite3_result_blob(ctx,s->bytes,s->size,SQLITE_TRANSIENT);
    else assert(0);
}
static void final(sqlite3_context *ctx) {
    ((Owner *)sqlite3_user_data(ctx))->finals++;
    result(ctx);
}
static void value(sqlite3_context *ctx) {
    ((Owner *)sqlite3_user_data(ctx))->values++;
    result(ctx);
}
static void inverse(sqlite3_context *ctx, int argc, sqlite3_value **argv) {
    assert(argc == 1);
    Owner *o = sqlite3_user_data(ctx); o->inverses++;
    State *s = sqlite3_aggregate_context(ctx, 0); assert(s);
    assert(sqlite3_value_type(argv[0]) == s->type);
    if (s->type == SQLITE_INTEGER) assert(sqlite3_value_int64(argv[0]) == s->integer);
    if (s->type == SQLITE_FLOAT) assert(sqlite3_value_double(argv[0]) == s->real);
    if (s->type == SQLITE_TEXT || s->type == SQLITE_BLOB) {
        const void *data = s->type == SQLITE_TEXT ? (const void *)sqlite3_value_text(argv[0]) : sqlite3_value_blob(argv[0]);
        assert(sqlite3_value_bytes(argv[0]) == s->size);
        if (s->size) assert(!memcmp(data, s->bytes, (size_t)s->size));
    }
    sqlite3_result_blob(ctx, "ignored", 7, SQLITE_TRANSIENT);
}
static int query(const char *name, const char *expression) {
    sqlite3 *db=NULL; sqlite3_stmt *stmt=NULL; Owner owner={0}; char sql[512];
    assert(sqlite3_open(window_catalog, &db)==0);
    assert(sqlite3_create_window_function(db, "agg_value", 1, SQLITE_UTF8, &owner, step, final, value, inverse, destroy)==0);
    snprintf(sql,sizeof sql,"WITH t(i) AS (VALUES(1),(2),(3)) SELECT agg_value(%s) OVER(ORDER BY i ROWS 1 PRECEDING) FROM t", expression);
    int prepare=sqlite3_prepare_v2(db, sql, -1, &stmt, NULL), terminal=prepare, rows=0;
    printf("{\"case\":\"%s\",\"prepare\":%d,\"rows\":[", name, prepare);
    if (!prepare) while ((terminal=sqlite3_step(stmt))==SQLITE_ROW) {
        int type=sqlite3_column_type(stmt,0);
        const unsigned char *data=sqlite3_column_blob(stmt,0);
        int size=sqlite3_column_bytes(stmt,0); assert(size>=0 && size<=64);
        printf("%s[%d,%d,\"",rows?",":"",type,size);
        for(int i=0;i<size;i++) printf("%02X",data[i]);
        printf("\"]"); rows++;
    }
    int cleanup=sqlite3_finalize(stmt),close=sqlite3_close(db);
    printf("],\"terminal\":%d,\"cleanup\":%d,\"close\":%d,\"steps\":%d,\"finals\":%d,\"values\":%d,\"inverses\":%d,\"destroyed\":%d}\n",terminal,cleanup,close,owner.steps,owner.finals,owner.values,owner.inverses,owner.destroyed);
    fflush(stdout); return 0;
}
static int run_case(int argc, char **argv) {
    static const struct {const char *name,*expression;} cases[]={
        {"null","NULL"}, {"integer","42"}, {"minimum_integer","-9223372036854775808"},
        {"maximum_integer","9223372036854775807"}, {"real","1.5"}, {"text","'hello'"},
        {"utf8","'caf\303\251'"}, {"blob","x'0001FF'"}, {"text_nul","'a'||char(0)||'b'"},
        {"empty_text","''"}, {"empty_blob","x''"}
    };
    for(unsigned i=0;i<sizeof cases/sizeof cases[0];i++) {
        if(argc>1 && strcmp(argv[1],cases[i].name)) continue;
        int rc=query(cases[i].name,cases[i].expression); if(rc) return rc;
    }
    return 0;
}

#undef puts
#undef printf
#include "c_window_values_cases.h"

int mako_sql_check_window_values(const char *catalog_name, const char *group) {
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
