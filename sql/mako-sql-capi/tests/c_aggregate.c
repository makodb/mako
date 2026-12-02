#include "sqlite3.h"
#include <assert.h>
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

/* Capture one observation before checking it against the SQLite reference. */
static char observation[8192];
static size_t observation_size;
static void append(const char *format, ...) {
    va_list args; va_start(args, format);
    int n = vsnprintf(observation + observation_size, sizeof observation - observation_size, format, args);
    va_end(args);
    assert(n >= 0 && (size_t)n < sizeof observation - observation_size);
    observation_size += (size_t)n;
}
#define printf append

typedef struct {
    int steps, finals, destroys, allocations, bad_zero, bad_pointer;
    int step_error, final_error;
    char trace[256];
} Owner;
typedef struct { sqlite3_int64 sum; int count, id; } Accumulator;

static void trace(Owner *owner, char kind, int id) {
    size_t n = strlen(owner->trace);
    snprintf(owner->trace+n, sizeof(owner->trace)-n, "%c%d;", kind, id);
}

static void destroy(void *p) { ((Owner *)p)->destroys++; }

static void step(sqlite3_context *ctx, int argc, sqlite3_value **argv) {
    Owner *owner = sqlite3_user_data(ctx);
    owner->steps++;
    Accumulator *previous = sqlite3_aggregate_context(ctx, 0);
    Accumulator *acc = sqlite3_aggregate_context(ctx, sizeof(*acc));
    if (!acc) { sqlite3_result_error_nomem(ctx); return; }
    if (!previous) {
        owner->allocations++;
        if (acc->sum != 0 || acc->count != 0 || acc->id != 0) owner->bad_zero++;
        acc->id = owner->allocations;
    } else if (previous != acc) owner->bad_pointer++;
    if (sqlite3_aggregate_context(ctx, sizeof(*acc) * 2) != acc) owner->bad_pointer++;
    for (int i = 0; i < argc; ++i) acc->sum += sqlite3_value_int64(argv[i]);
    acc->count++;
    trace(owner, 's', acc->id);
    if (owner->step_error == 2 && owner->steps == 2) sqlite3_interrupt(sqlite3_context_db_handle(ctx));
    if (owner->step_error == 3 && owner->steps == 2) sqlite3_result_error_nomem(ctx);
    if (owner->step_error == 1 && owner->steps == 2) sqlite3_result_error(ctx, "aggregate step failed", -1);
}

static void final(sqlite3_context *ctx) {
    Owner *owner = sqlite3_user_data(ctx);
    owner->finals++;
    Accumulator *acc = sqlite3_aggregate_context(ctx, 0);
    if (owner->final_error == 2 && !acc) {
        acc = sqlite3_aggregate_context(ctx, sizeof(*acc));
        if (!acc) { sqlite3_result_error_nomem(ctx); return; }
        owner->allocations++;
        if (acc->sum != 0 || acc->count != 0 || acc->id != 0) owner->bad_zero++;
        acc->id = owner->allocations;
    }
    trace(owner, 'f', acc ? acc->id : 0);
    if (owner->final_error == 3) sqlite3_interrupt(sqlite3_context_db_handle(ctx));
    if (owner->final_error == 4) sqlite3_result_error_nomem(ctx);
    else if (owner->final_error == 1) sqlite3_result_error(ctx, "aggregate final failed", -1);
    else sqlite3_result_int64(ctx, acc ? acc->sum : -999);
}

static int query(const char *catalog_name, const char *name, const char *sql, int arity, int early, int step_error, int final_error, const char *expected) {
    observation_size = 0; observation[0] = 0;
    sqlite3 *db = NULL;
    if (sqlite3_open(catalog_name, &db) != SQLITE_OK) return 2;
    if (sqlite3_exec(db, "DROP TABLE IF EXISTS t; CREATE TABLE t(x); INSERT INTO t VALUES(1),(2),(3)", NULL, NULL, NULL) != SQLITE_OK) return 3;
    Owner owner = {0}; owner.step_error = step_error; owner.final_error = final_error;
    int registration = sqlite3_create_function_v2(db, "observe", arity, SQLITE_UTF8,
                                                 &owner, NULL, step, final, destroy);
    printf("{\"case\":\"%s\",\"registration\":%d", name, registration);
    if (registration == SQLITE_OK) {
        sqlite3_stmt *stmt = NULL;
        int prepare = sqlite3_prepare_v2(db, sql, -1, &stmt, NULL);
        int terminal = prepare;
        printf(",\"prepare\":%d,\"rows\":[", prepare);
        int rows = 0;
        if (prepare == SQLITE_OK) {
            while ((terminal = sqlite3_step(stmt)) == SQLITE_ROW) {
                printf("%s[", rows ? "," : "");
                for (int i = 0; i < sqlite3_column_count(stmt); ++i)
                    printf("%s%lld", i ? "," : "", (long long)sqlite3_column_int64(stmt, i));
                printf("]"); rows++;
                if (early) break;
            }
        }
        int before_cleanup = owner.finals;
        int cleanup = early == 1 ? sqlite3_reset(stmt) : sqlite3_finalize(stmt);
        if (early == 1) sqlite3_finalize(stmt);
        printf("],\"terminal\":%d,\"cleanup\":%d,\"finals_before_cleanup\":%d",
               terminal, cleanup, before_cleanup);
    }
    int close_rc = sqlite3_close(db);
    printf(",\"close\":%d,\"steps\":%d,\"finals\":%d,\"destroys\":%d,"
           "\"allocations\":%d,\"bad_zero\":%d,\"bad_pointer\":%d,\"trace\":\"%s\"}\n",
           close_rc, owner.steps, owner.finals, owner.destroys, owner.allocations, owner.bad_zero, owner.bad_pointer, owner.trace);
    int different = strcmp(observation, expected) != 0;
    assert(observation_size >= 2);
    fwrite(observation, 1, observation_size - 2, stdout);
    fprintf(stdout, ",\"pass\":%d}\n", !different); fflush(stdout);
    if (different) fprintf(stderr, "%s: expected %sactual %s", name, expected, observation);
    return different;
}

#undef printf

typedef struct {
    const char *group, *name, *sql;
    int arity, early, step_error, final_error;
    const char *expected;
} AggregateCase;
#include "c_aggregate_cases.h"

int mako_sql_check_aggregate(const char *catalog_name, const char *group) {
    int failures = 0; unsigned selected = 0;
    for (unsigned i = 0; i < sizeof aggregate_cases / sizeof aggregate_cases[0]; i++) {
        const AggregateCase *c = &aggregate_cases[i];
        if (strcmp(group, c->group)) continue;
        selected++;
        failures += query(catalog_name, c->name, c->sql, c->arity, c->early,
                          c->step_error, c->final_error, c->expected) != 0;
    }
    assert(selected == 15);
    return failures != 0;
}
