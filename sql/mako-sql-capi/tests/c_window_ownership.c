#include "sqlite3.h"
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "c_window_fixture.h"
#define printf window_append
#define puts(text) window_append("%s\n", text)

typedef struct Owner Owner;
struct Owner {
    sqlite3 *db;
    Owner *next;
    int id, destroyed, steps, finals, values, inverses;
    int phase, nested, close_in_value, reenter_destroy, action_rc, action_value, attempts;
};
typedef struct { sqlite3_int64 sum; } State;
static const char *case_name;
static const char *sql = "WITH t(x) AS (VALUES(1),(2),(3)) SELECT observe(x) OVER(ORDER BY x ROWS 1 PRECEDING) FROM t";
static int install(sqlite3 *, Owner *);
static int query(sqlite3 *db, const char *text, int *value) {
    sqlite3_stmt *stmt = NULL;
    int rc = sqlite3_prepare_v2(db, text, -1, &stmt, NULL);
    if (!rc) {
        rc = sqlite3_step(stmt);
        if (rc == SQLITE_ROW) *value = sqlite3_column_int(stmt,0);
    }
    sqlite3_finalize(stmt);
    return rc;
}
static void observe(const char *event, int code, int value, Owner *a, Owner *b) {
    printf("{\"case\":\"%s\",\"event\":\"%s\",\"code\":%d,\"value\":%d,\"a\":[%d,%d,%d,%d,%d,%d,%d,%d],\"b\":[%d,%d,%d,%d,%d,%d,%d,%d]}\n",
           case_name,event,code,value,
           a->destroyed,a->steps,a->finals,a->values,a->inverses,a->attempts,a->action_rc,a->action_value,
           b->destroyed,b->steps,b->finals,b->values,b->inverses,b->attempts,b->action_rc,b->action_value);
    fflush(stdout);
}
static void action(sqlite3_context *ctx, int phase) {
    Owner *o = sqlite3_user_data(ctx);
    assert(sqlite3_context_db_handle(ctx) == o->db);
    if (o->phase == phase) {
        o->attempts++;
        if (o->nested) o->action_rc = query(o->db,"SELECT 19",&o->action_value);
        else o->action_rc = install(o->db,o->next);
    }
    if (phase == 3 && o->close_in_value && o->values == 1) {
        o->attempts++;
        o->action_rc = sqlite3_close_v2(o->db);
    }
}
static void step(sqlite3_context *ctx, int argc, sqlite3_value **argv) {
    assert(argc == 1);
    Owner *o = sqlite3_user_data(ctx); o->steps++;
    State *s = sqlite3_aggregate_context(ctx,sizeof(*s)); assert(s);
    s->sum += sqlite3_value_int64(argv[0]);
    action(ctx,1);
}
static void final(sqlite3_context *ctx) {
    Owner *o = sqlite3_user_data(ctx); o->finals++;
    State *s = sqlite3_aggregate_context(ctx,0);
    action(ctx,2);
    sqlite3_result_int64(ctx,(s?s->sum:0)+o->id);
}
static void value(sqlite3_context *ctx) {
    Owner *o = sqlite3_user_data(ctx); o->values++;
    State *s = sqlite3_aggregate_context(ctx,0);
    action(ctx,3);
    sqlite3_result_int64(ctx,(s?s->sum:0)+o->id);
}
static void inverse(sqlite3_context *ctx, int argc, sqlite3_value **argv) {
    assert(argc == 1);
    Owner *o = sqlite3_user_data(ctx); o->inverses++;
    State *s = sqlite3_aggregate_context(ctx,0); assert(s);
    s->sum -= sqlite3_value_int64(argv[0]);
    action(ctx,4);
}
static void destroy(void *p) {
    Owner *o = p; o->destroyed++;
    if (o->reenter_destroy) {
        o->attempts++;
        o->action_rc = query(o->db,sql,&o->action_value);
        if (o->reenter_destroy == 2) o->action_rc = install(o->db,o->next);
    }
}
static int install(sqlite3 *db, Owner *o) {
    o->db = db;
    return sqlite3_create_window_function(db,"observe",1,SQLITE_UTF8,o,step,final,value,inverse,destroy);
}
static sqlite3 *open_db(void) {
    sqlite3 *db = NULL; assert(sqlite3_open(window_catalog,&db)==0); return db;
}
static void drain(sqlite3_stmt *stmt, Owner *a, Owner *b) {
    int rc;
    while ((rc=sqlite3_step(stmt))==SQLITE_ROW)
        observe("row",rc,sqlite3_column_int(stmt,0),a,b);
    observe("terminal",rc,0,a,b);
}
static void connection_case(int mode) {
    Owner a={.id=10},b={.id=20};
    sqlite3 *db=open_db(),*other=open_db();
    assert(install(db,&a)==0); assert(install(other,&b)==0);
    int n=0,rc=query(db,sql,&n); observe("first_connection",rc,n,&a,&b);
    rc=query(other,sql,&n); observe("second_connection",rc,n,&a,&b);
    assert(sqlite3_close(other)==0);
    sqlite3_stmt *stmt=NULL; assert(sqlite3_prepare_v2(db,sql,-1,&stmt,NULL)==0);
    if (mode==1) { assert(sqlite3_step(stmt)==SQLITE_ROW); observe("before_close_row",SQLITE_ROW,sqlite3_column_int(stmt,0),&a,&b); }
    rc=mode==2?sqlite3_close(db):sqlite3_close_v2(db);
    observe("close_with_statement",rc,0,&a,&b);
    drain(stmt,&a,&b);
    rc=sqlite3_finalize(stmt); observe("finalize",rc,0,&a,&b);
    if (mode==2) { rc=sqlite3_close(db); observe("retry_close",rc,0,&a,&b); }
}
static void callback_case(int phase, int nested, int close_in_value) {
    sqlite3 *db=open_db(); Owner b={.id=20},a={.id=10,.phase=phase,.nested=nested,.next=&b,.close_in_value=close_in_value};
    assert(install(db,&a)==0); sqlite3_stmt *stmt=NULL;
    assert(sqlite3_prepare_v2(db,sql,-1,&stmt,NULL)==0);
    drain(stmt,&a,&b);
    int rc=sqlite3_finalize(stmt); observe("finalize",rc,0,&a,&b);
    if (!close_in_value) { rc=sqlite3_close(db); observe("close",rc,0,&a,&b); }
}
static void replacement_case(int mode) {
    sqlite3 *db=open_db(); Owner a={.id=10},b={.id=20};
    assert(install(db,&a)==0); sqlite3_stmt *stmt=NULL;
    assert(sqlite3_prepare_v2(db,sql,-1,&stmt,NULL)==0);
    if (mode==1 || mode==2) drain(stmt,&a,&b);
    if (mode==3) { assert(sqlite3_step(stmt)==SQLITE_ROW); observe("active_row",SQLITE_ROW,sqlite3_column_int(stmt,0),&a,&b); }
    int rc=mode==4?sqlite3_create_window_function(db,"observe",1,SQLITE_UTF8,NULL,NULL,NULL,NULL,NULL,NULL):install(db,&b);
    observe("replace",rc,0,&a,&b);
    if (mode==1 || mode==3) { rc=sqlite3_reset(stmt); observe("reset",rc,0,&a,&b); }
    drain(stmt,&a,&b);
    rc=sqlite3_finalize(stmt); observe("finalize",rc,0,&a,&b);
    rc=sqlite3_close(db); observe("close",rc,0,&a,&b);
}
static void destructor_case(int mode) {
    sqlite3 *db=open_db(); Owner c={.id=30},b={.id=20},a={.id=10,.reenter_destroy=mode,.next=&c};
    assert(install(db,&a)==0);
    int rc=install(db,&b),n=0; observe("replacement",rc,0,&a,&b);
    rc=query(db,sql,&n); observe("replacement_value",rc,n,&a,&b);
    rc=sqlite3_close(db); observe("close",rc,c.destroyed,&a,&b);
}
static int run_case(int argc, char **argv) {
    assert(argc==2); case_name=argv[1];
    if (!strcmp(case_name,"zombie_prepared")) connection_case(0);
    else if (!strcmp(case_name,"zombie_running")) connection_case(1);
    else if (!strcmp(case_name,"close_busy")) connection_case(2);
    else if (!strncmp(case_name,"replace_phase_",14)) callback_case(atoi(case_name+14),0,0);
    else if (!strncmp(case_name,"nested_phase_",13)) callback_case(atoi(case_name+13),1,0);
    else if (!strcmp(case_name,"close_in_value")) callback_case(0,0,1);
    else if (!strncmp(case_name,"replacement_",12)) replacement_case(atoi(case_name+12));
    else if (!strncmp(case_name,"destructor_",11)) destructor_case(atoi(case_name+11));
    else return 2;
    return 0;
}

#undef puts
#undef printf
#include "c_window_ownership_cases.h"

int mako_sql_check_window_ownership(const char *catalog_name, const char *group) {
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
