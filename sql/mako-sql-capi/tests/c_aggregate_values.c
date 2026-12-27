#include "sqlite3.h"
#include <stdarg.h>
#include <assert.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

#include "c_aggregate_values_cases.h"
static unsigned observed;
static int failures;
static void observe(const char *format, ...) {
    char text[2048]; va_list args; va_start(args,format);
    int n=vsnprintf(text,sizeof text,format,args); va_end(args);
    assert(n>=2 && (size_t)n<sizeof text);
    assert(observed<sizeof expected_values/sizeof expected_values[0]);
    int pass=!strcmp(text,expected_values[observed++]); failures+=!pass;
    fwrite(text,1,(size_t)n-2,stdout);
    fprintf(stdout,",\"pass\":%d}\n",pass); fflush(stdout);
    if (!pass) fprintf(stderr,"expected %sactual %s",expected_values[observed-1],text);
}
#define printf observe

typedef struct { int steps, finals, destroyed; } Owner;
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
static void final(sqlite3_context *ctx) {
    Owner *owner=sqlite3_user_data(ctx); owner->finals++;
    State *s=sqlite3_aggregate_context(ctx,0);
    if (!s || s->type==SQLITE_NULL) sqlite3_result_null(ctx);
    else if (s->type==SQLITE_INTEGER) sqlite3_result_int64(ctx,s->integer);
    else if (s->type==SQLITE_FLOAT) sqlite3_result_double(ctx,s->real);
    else if (s->type==SQLITE_TEXT) sqlite3_result_text(ctx,(const char *)s->bytes,s->size,SQLITE_TRANSIENT);
    else if (s->type==SQLITE_BLOB) sqlite3_result_blob(ctx,s->bytes,s->size,SQLITE_TRANSIENT);
    else assert(0);
}
static int query(const char *catalog_name,const char *name,const char *expression) {
    sqlite3 *db=NULL; sqlite3_stmt *stmt=NULL; Owner owner={0}; char sql[512];
    assert(sqlite3_open(catalog_name,&db)==0);
    assert(sqlite3_create_function_v2(db,"agg_value",1,SQLITE_UTF8,&owner,NULL,step,final,destroy)==0);
    snprintf(sql,sizeof sql,"SELECT agg_value(%s)",expression);
    int prepare=sqlite3_prepare_v2(db,sql,-1,&stmt,NULL),first=prepare,type=-1,size=-1,terminal=prepare;
    char hex[129]="";
    if (!prepare) {
        first=sqlite3_step(stmt);
        if (first==SQLITE_ROW) {
            type=sqlite3_column_type(stmt,0);
            const unsigned char *data=sqlite3_column_blob(stmt,0); size=sqlite3_column_bytes(stmt,0);
            assert(size>=0 && size<=64);
            for(int i=0;i<size;i++) snprintf(hex+2*i,sizeof hex-2*(size_t)i,"%02X",data[i]);
            terminal=sqlite3_step(stmt);
        } else terminal=first;
    }
    int cleanup=sqlite3_finalize(stmt),close=sqlite3_close(db);
    printf("{\"case\":\"%s\",\"prepare\":%d,\"first\":%d,\"type\":%d,\"bytes\":%d,\"hex\":\"%s\",\"terminal\":%d,\"cleanup\":%d,\"close\":%d,\"steps\":%d,\"finals\":%d,\"destroyed\":%d}\n",name,prepare,first,type,size,hex,terminal,cleanup,close,owner.steps,owner.finals,owner.destroyed);
    fflush(stdout); return 0;
}
#undef printf
int mako_sql_check_aggregate_values(const char *catalog_name) {
    observed=0; failures=0;
    static const struct {const char *name,*expression;} cases[]={
        {"null","NULL"}, {"integer","42"}, {"minimum_integer","-9223372036854775808"},
        {"maximum_integer","9223372036854775807"}, {"real","1.5"}, {"text","'hello'"},
        {"utf8","'caf\303\251'"}, {"blob","x'0001FF'"}, {"text_nul","'a'||char(0)||'b'"},
        {"empty_text","''"}, {"empty_blob","x''"}
    };
    for(unsigned i=0;i<sizeof cases/sizeof cases[0];i++) {
        int rc=query(catalog_name,cases[i].name,cases[i].expression); if(rc) return rc;
    }
    assert(observed==11);
    return failures!=0;
}
