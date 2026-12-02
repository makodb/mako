#include "sqlite3.h"
#include <assert.h>
#include <stdio.h>

#include "c_window_fixture.h"
#define printf window_append
#define puts(text) window_append("%s\n", text)

typedef struct { int destroyed, steps, finals, values, inverses; } Owner;
static void destroy(void *p) { ((Owner *)p)->destroyed++; }
static void step(sqlite3_context *ctx, int argc, sqlite3_value **args) {
    (void)argc; (void)args; ((Owner *)sqlite3_user_data(ctx))->steps++;
}
static void final(sqlite3_context *ctx) {
    ((Owner *)sqlite3_user_data(ctx))->finals++; sqlite3_result_int(ctx,42);
}
static void value(sqlite3_context *ctx) {
    ((Owner *)sqlite3_user_data(ctx))->values++; sqlite3_result_int(ctx,42);
}
static void inverse(sqlite3_context *ctx, int argc, sqlite3_value **args) {
    (void)argc; (void)args; ((Owner *)sqlite3_user_data(ctx))->inverses++;
}
static int run_case(int argc, char **argv) {
    (void)argc; (void)argv;
    for (int mask=0;mask<16;mask++) {
        sqlite3 *db=NULL; Owner owner={0};
        assert(sqlite3_open(window_catalog,&db)==0);
        assert(sqlite3_exec(db,"DROP TABLE IF EXISTS mako_window_input; CREATE TABLE mako_window_input(x); INSERT INTO mako_window_input VALUES(1),(2),(3)",NULL,NULL,NULL)==0);
        int rc=sqlite3_create_window_function(db,"observe",1,SQLITE_UTF8,&owner,
            mask&1?step:NULL,mask&2?final:NULL,mask&4?value:NULL,mask&8?inverse:NULL,destroy);
        int before=owner.destroyed,ordinary=-1,window=-1;
        if (!rc) {
            ordinary=sqlite3_exec(db,"SELECT observe(x) FROM mako_window_input",NULL,NULL,NULL);
            window=sqlite3_exec(db,"SELECT observe(x) OVER(ORDER BY x ROWS 1 PRECEDING) FROM mako_window_input",NULL,NULL,NULL);
        }
        int close=sqlite3_close(db);
        printf("{\"mask\":%d,\"registration\":%d,\"before_close\":%d,\"after_close\":%d,\"close\":%d,\"ordinary\":%d,\"window\":%d,\"steps\":%d,\"finals\":%d,\"values\":%d,\"inverses\":%d}\n",
            mask,rc,before,owner.destroyed,close,ordinary,window,owner.steps,owner.finals,owner.values,owner.inverses);
    }
    return 0;
}

#undef puts
#undef printf
#include "c_window_registration_cases.h"

int mako_sql_check_window_registration(const char *catalog_name, const char *group) {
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
