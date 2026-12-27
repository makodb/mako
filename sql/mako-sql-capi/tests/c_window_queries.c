#include "sqlite3.h"
#include <stdint.h>
#include <stdio.h>
#include <string.h>

#include "c_window_fixture.h"
#define printf window_append
#define puts(text) window_append("%s\n", text)

typedef struct {
    int steps, finals, values, inverses, destroys, allocations, bad_zero, bad_pointer;
    int step_error, final_error, value_error, inverse_error;
    char trace[2048];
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

static void value(sqlite3_context *ctx) {
    Owner *owner = sqlite3_user_data(ctx);
    owner->values++;
    Accumulator *acc = sqlite3_aggregate_context(ctx, 0);
    trace(owner, 'v', acc ? acc->id : 0);
    if (owner->value_error && owner->values == 2) {
        if (owner->value_error == 2) sqlite3_interrupt(sqlite3_context_db_handle(ctx));
        else if (owner->value_error == 3) { sqlite3_result_error_nomem(ctx); return; }
        else { sqlite3_result_error(ctx, "window value failed", -1); return; }
    }
    sqlite3_result_int64(ctx, acc ? acc->sum : -999);
}

static void inverse(sqlite3_context *ctx, int argc, sqlite3_value **argv) {
    Owner *owner = sqlite3_user_data(ctx);
    owner->inverses++;
    Accumulator *acc = sqlite3_aggregate_context(ctx, 0);
    if (!acc) { owner->bad_pointer++; return; }
    for (int i = 0; i < argc; ++i) acc->sum -= sqlite3_value_int64(argv[i]);
    acc->count--;
    trace(owner, 'i', acc->id);
    if (owner->inverse_error == 1) sqlite3_result_error(ctx, "window inverse failed", -1);
    if (owner->inverse_error == 2) sqlite3_interrupt(sqlite3_context_db_handle(ctx));
    if (owner->inverse_error == 3) sqlite3_result_error_nomem(ctx);
}

static int query(const char *name, const char *sql, int arity, int early, int step_error, int final_error, int value_error, int inverse_error) {
    sqlite3 *db = NULL;
    if (sqlite3_open(window_catalog, &db) != SQLITE_OK) return 2;
    if (sqlite3_exec(db, "DROP TABLE IF EXISTS mako_window_input; CREATE TABLE mako_window_input(x); INSERT INTO mako_window_input VALUES(1),(2),(3)", NULL, NULL, NULL) != SQLITE_OK) return 3;
    Owner owner = {0}; owner.step_error = step_error; owner.final_error = final_error;
    owner.value_error = value_error; owner.inverse_error = inverse_error;
    int registration = sqlite3_create_window_function(db, "observe", arity, SQLITE_UTF8 | (strstr(name,"deterministic") ? SQLITE_DETERMINISTIC : 0),
                                                 &owner, step, final, value, inverse, destroy);
    printf("{\"case\":\"%s\",\"registration\":%d", name, registration);
    if (registration == SQLITE_OK) {
        sqlite3_stmt *stmt = NULL;
        int prepare = sqlite3_prepare_v2(db, sql, -1, &stmt, NULL);
        if (prepare) fprintf(stderr,"prepare error: %s\n",sqlite3_errmsg(db));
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
           "\"values\":%d,\"inverses\":%d,\"allocations\":%d,\"bad_zero\":%d,\"bad_pointer\":%d,\"trace\":\"%s\"}\n",
           close_rc, owner.steps, owner.finals, owner.destroys, owner.values, owner.inverses, owner.allocations, owner.bad_zero, owner.bad_pointer, owner.trace);
    fflush(stdout);
    return 0;
}

static int run_case(int argc, char **argv) {
    static const struct { const char *name, *sql; int arity, early, step_error, final_error, value_error, inverse_error; } cases[] = {
        {"running", "SELECT x,observe(x) OVER(ORDER BY x ROWS UNBOUNDED PRECEDING) FROM mako_window_input", 1,0,0,0,0,0},
        {"sliding", "SELECT x,observe(x) OVER(ORDER BY x ROWS 1 PRECEDING) FROM mako_window_input", 1,0,0,0,0,0},
        {"following", "SELECT x,observe(x) OVER(ORDER BY x ROWS BETWEEN 1 PRECEDING AND 1 FOLLOWING) FROM mako_window_input", 1,0,0,0,0,0},
        {"unbounded_following", "SELECT x,observe(x) OVER(ORDER BY x ROWS BETWEEN CURRENT ROW AND UNBOUNDED FOLLOWING) FROM mako_window_input", 1,0,0,0,0,0},
        {"range", "SELECT x,observe(x) OVER(ORDER BY x RANGE BETWEEN 1 PRECEDING AND CURRENT ROW) FROM mako_window_input", 1,0,0,0,0,0},
        {"groups", "SELECT x,observe(x) OVER(ORDER BY x%2 GROUPS 1 PRECEDING) FROM mako_window_input ORDER BY x", 1,0,0,0,0,0},
        {"exclude_row", "SELECT x,observe(x) OVER(ORDER BY x ROWS BETWEEN 1 PRECEDING AND 1 FOLLOWING EXCLUDE CURRENT ROW) FROM mako_window_input", 1,0,0,0,0,0},
        {"exclude_group", "SELECT x,observe(x) OVER(ORDER BY x%2 GROUPS 1 PRECEDING EXCLUDE GROUP) FROM mako_window_input ORDER BY x", 1,0,0,0,0,0},
        {"exclude_ties", "SELECT x,observe(x) OVER(ORDER BY x%2 GROUPS 1 PRECEDING EXCLUDE TIES) FROM mako_window_input ORDER BY x", 1,0,0,0,0,0},
        {"partition", "SELECT x,observe(x) OVER(PARTITION BY x%2 ORDER BY x ROWS 1 PRECEDING) FROM mako_window_input ORDER BY x", 1,0,0,0,0,0},
        {"filter", "SELECT x,observe(x) FILTER(WHERE x>1) OVER(ORDER BY x ROWS 1 PRECEDING) FROM mako_window_input", 1,0,0,0,0,0},
        {"filter_empty", "SELECT x,observe(x) FILTER(WHERE 0) OVER(ORDER BY x ROWS 1 PRECEDING) FROM mako_window_input", 1,0,0,0,0,0},
        {"empty", "SELECT observe(x) OVER(ORDER BY x) FROM mako_window_input WHERE 0", 1,0,0,0,0,0},
        {"variadic_zero", "SELECT x,observe() OVER(ORDER BY x ROWS 1 PRECEDING) FROM mako_window_input", -1,0,0,0,0,0},
        {"variadic_many", "SELECT x,observe(x,x+10) OVER(ORDER BY x ROWS 1 PRECEDING) FROM mako_window_input", -1,0,0,0,0,0},
        {"named", "SELECT x,observe(x) OVER w FROM mako_window_input WINDOW w AS(ORDER BY x ROWS 1 PRECEDING)", 1,0,0,0,0,0},
        {"two", "SELECT observe(x) OVER(ORDER BY x ROWS 1 PRECEDING),observe(x) OVER(ORDER BY x ROWS 1 PRECEDING) FROM mako_window_input", 1,0,0,0,0,0},
        {"aggregate", "SELECT observe(x) FROM mako_window_input", 1,0,0,0,0,0},
        {"aggregate_groups", "SELECT x%2,observe(x) FROM mako_window_input GROUP BY x%2 ORDER BY x%2", 1,0,0,0,0,0},
        {"aggregate_empty", "SELECT observe(x) FROM mako_window_input WHERE 0", 1,0,0,0,0,0},
        {"step_error", "SELECT x,observe(x) OVER(ORDER BY x ROWS 1 PRECEDING) FROM mako_window_input", 1,0,1,0,0,0},
        {"step_interrupt", "SELECT x,observe(x) OVER(ORDER BY x ROWS 1 PRECEDING) FROM mako_window_input", 1,0,2,0,0,0},
        {"inverse_error", "SELECT x,observe(x) OVER(ORDER BY x ROWS 1 PRECEDING) FROM mako_window_input", 1,0,0,0,0,1},
        {"value_error", "SELECT x,observe(x) OVER(ORDER BY x ROWS 1 PRECEDING) FROM mako_window_input", 1,0,0,0,1,0},
        {"final_error", "SELECT x,observe(x) OVER(ORDER BY x ROWS 1 PRECEDING) FROM mako_window_input", 1,0,0,1,0,0},
        {"aggregate_final_error", "SELECT observe(x) FROM mako_window_input", 1,0,0,1,0,0},
        {"early_reset", "SELECT x,observe(x) OVER(ORDER BY x ROWS 1 PRECEDING) FROM mako_window_input", 1,1,0,0,0,0},
        {"early_finalize", "SELECT x,observe(x) OVER(ORDER BY x ROWS 1 PRECEDING) FROM mako_window_input", 1,2,0,0,0,0},
        {"distinct_rejected", "SELECT observe(DISTINCT x) OVER(ORDER BY x) FROM mako_window_input", 1,0,0,0,0,0},
        {"null", "SELECT x,observe(NULL) OVER(ORDER BY x ROWS 1 PRECEDING) FROM mako_window_input", 1,0,0,0,0,0},
        {"window_final_allocation", "SELECT x,observe(x) OVER(ORDER BY x ROWS 1 PRECEDING) FROM mako_window_input", 1,0,0,2,0,0},
        {"window_final_interrupt", "SELECT x,observe(x) OVER(ORDER BY x ROWS 1 PRECEDING) FROM mako_window_input", 1,0,0,3,0,0},
        {"window_final_nomem", "SELECT x,observe(x) OVER(ORDER BY x ROWS 1 PRECEDING) FROM mako_window_input", 1,0,0,4,0,0},
        {"excluded_final_allocation", "SELECT x,observe(x) OVER(ORDER BY x ROWS 1 PRECEDING EXCLUDE CURRENT ROW) FROM mako_window_input", 1,0,0,2,0,0},
        {"excluded_final_interrupt", "SELECT x,observe(x) OVER(ORDER BY x ROWS 1 PRECEDING EXCLUDE CURRENT ROW) FROM mako_window_input", 1,0,0,3,0,0},
        {"excluded_final_nomem", "SELECT x,observe(x) OVER(ORDER BY x ROWS 1 PRECEDING EXCLUDE CURRENT ROW) FROM mako_window_input", 1,0,0,4,0,0},
        {"ordinary_final_allocation", "SELECT observe(x) FROM mako_window_input", 1,0,0,2,0,0},
        {"ordinary_final_interrupt", "SELECT observe(x) FROM mako_window_input", 1,0,0,3,0,0},
        {"ordinary_final_nomem", "SELECT observe(x) FROM mako_window_input", 1,0,0,4,0,0},
        {"step_nomem", "SELECT x,observe(x) OVER(ORDER BY x ROWS 1 PRECEDING) FROM mako_window_input", 1,0,3,0,0,0},
        {"value_interrupt", "SELECT x,observe(x) OVER(ORDER BY x ROWS 1 PRECEDING) FROM mako_window_input", 1,0,0,0,2,0},
        {"value_nomem", "SELECT x,observe(x) OVER(ORDER BY x ROWS 1 PRECEDING) FROM mako_window_input", 1,0,0,0,3,0},
        {"inverse_interrupt", "SELECT x,observe(x) OVER(ORDER BY x ROWS 1 PRECEDING) FROM mako_window_input", 1,0,0,0,0,2},
        {"inverse_nomem", "SELECT x,observe(x) OVER(ORDER BY x ROWS 1 PRECEDING) FROM mako_window_input", 1,0,0,0,0,3},
        {"empty_frame", "SELECT x,observe(x) OVER(ORDER BY x ROWS BETWEEN 2 PRECEDING AND 1 PRECEDING) FROM mako_window_input", 1,0,0,0,0,0},
        {"empty_frame_following", "SELECT x,observe(x) OVER(ORDER BY x ROWS BETWEEN 1 FOLLOWING AND 2 FOLLOWING) FROM mako_window_input", 1,0,0,0,0,0},
        {"exclude_empty", "SELECT x,observe(x) OVER(ORDER BY x ROWS CURRENT ROW EXCLUDE CURRENT ROW) FROM mako_window_input", 1,0,0,0,0,0},
        {"filtered_partition", "SELECT x,observe(x) FILTER(WHERE x%2=0) OVER(PARTITION BY x%2 ORDER BY x ROWS 1 PRECEDING) FROM mako_window_input ORDER BY x", 1,0,0,0,0,0},
        {"star", "SELECT observe(*) OVER(ORDER BY x ROWS 1 PRECEDING) FROM mako_window_input", 0,0,0,0,0,0},
        {"variadic_three", "SELECT observe(x,x+10,x+100) OVER(ORDER BY x ROWS 1 PRECEDING) FROM mako_window_input", -1,0,0,0,0,0},
        {"different_calls", "SELECT observe(x) OVER w,observe(x,x+10) OVER w FROM mako_window_input WINDOW w AS(ORDER BY x ROWS 1 PRECEDING)", -1,0,0,0,0,0},
        {"mixed_builtin", "SELECT observe(x) OVER w,sum(x) OVER w FROM mako_window_input WINDOW w AS(ORDER BY x ROWS 1 PRECEDING)", 1,0,0,0,0,0},
        {"mixed_ordinary", "SELECT sum(x),observe(sum(x)) OVER(ORDER BY x%2) FROM mako_window_input GROUP BY x%2", 1,0,0,0,0,0},
        {"descending", "SELECT observe(x) OVER(ORDER BY x DESC ROWS 1 PRECEDING) FROM mako_window_input", 1,0,0,0,0,0},
        {"limit", "SELECT observe(x) OVER(ORDER BY x ROWS 1 PRECEDING) FROM mako_window_input LIMIT 1", 1,0,0,0,0,0},
        {"offset", "SELECT observe(x) OVER(ORDER BY x ROWS 1 PRECEDING) FROM mako_window_input LIMIT 1 OFFSET 1", 1,0,0,0,0,0},
        {"metadata", "SELECT type='w',narg,flags FROM pragma_function_list WHERE name='observe'", 1,0,0,0,0,0},
        {"two_deterministic", "SELECT observe(x) OVER w,observe(x) OVER w FROM mako_window_input WINDOW w AS(ORDER BY x ROWS 1 PRECEDING)", 1,0,0,0,0,0},
        {"outer_two", "SELECT observe(x) OVER(ORDER BY x),observe(x) OVER(ORDER BY x),sum(x) OVER(ORDER BY x DESC) FROM mako_window_input", 1,0,0,0,0,0},
        {"outer_two_deterministic", "SELECT observe(x) OVER(ORDER BY x),observe(x) OVER(ORDER BY x),sum(x) OVER(ORDER BY x DESC) FROM mako_window_input", 1,0,0,0,0,0},
        {"excluded_no_others_interrupt", "SELECT x,observe(x) OVER(ORDER BY x ROWS 1 PRECEDING EXCLUDE NO OTHERS) FROM mako_window_input", 1,0,0,3,0,0},
        {"excluded_group_interrupt", "SELECT x,observe(x) OVER(ORDER BY x ROWS 1 PRECEDING EXCLUDE GROUP) FROM mako_window_input", 1,0,0,3,0,0},
        {"excluded_ties_interrupt", "SELECT x,observe(x) OVER(ORDER BY x ROWS 1 PRECEDING EXCLUDE TIES) FROM mako_window_input", 1,0,0,3,0,0},
        {"reset_final_nomem", "SELECT x,observe(x) OVER(ORDER BY x ROWS 1 PRECEDING) FROM mako_window_input", 1,1,0,4,0,0},
        {"finalize_final_nomem", "SELECT x,observe(x) OVER(ORDER BY x ROWS 1 PRECEDING) FROM mako_window_input", 1,2,0,4,0,0},
        {"step_error_final_nomem", "SELECT x,observe(x) OVER(ORDER BY x ROWS 1 PRECEDING) FROM mako_window_input", 1,0,1,4,0,0},
        {"value_error_final_nomem", "SELECT x,observe(x) OVER(ORDER BY x ROWS 1 PRECEDING) FROM mako_window_input", 1,0,0,4,1,0},
        {"inverse_error_final_nomem", "SELECT x,observe(x) OVER(ORDER BY x ROWS 1 PRECEDING) FROM mako_window_input", 1,0,0,4,0,1},
        {"interrupt_final_nomem", "SELECT x,observe(x) OVER(ORDER BY x ROWS 1 PRECEDING) FROM mako_window_input", 1,0,2,4,0,0},
        {"ordinary_step_error_final_nomem", "SELECT observe(x) FROM mako_window_input", 1,0,1,4,0,0},
        {"ordinary_interrupt_final_nomem", "SELECT observe(x) FROM mako_window_input", 1,0,2,4,0,0},
        {"partition_final_nomem", "SELECT x,observe(x) OVER(PARTITION BY x%2 ORDER BY x ROWS 1 PRECEDING) FROM mako_window_input", 1,0,0,4,0,0},
        {"partition_sorted_final_nomem", "SELECT x,observe(x) OVER(PARTITION BY x%2 ORDER BY x ROWS 1 PRECEDING) FROM mako_window_input ORDER BY x", 1,0,0,4,0,0},
        {"empty_final_nomem", "SELECT observe(x) OVER(ORDER BY x) FROM mako_window_input WHERE 0", 1,0,0,4,0,0},
        {"filter_empty_final_nomem", "SELECT observe(x) FILTER(WHERE 0) OVER(ORDER BY x) FROM mako_window_input", 1,0,0,4,0,0},
        {"excluded_two_interrupt", "SELECT observe(x) OVER w,observe(x+10) OVER w FROM mako_window_input WINDOW w AS(ORDER BY x ROWS 1 PRECEDING EXCLUDE CURRENT ROW)", 1,0,0,3,0,0},
    };
    if (argc != 2) return 4;
    for (size_t i=0; i<sizeof(cases)/sizeof(cases[0]); ++i)
        if (!strcmp(argv[1],cases[i].name))
            return query(cases[i].name,cases[i].sql,cases[i].arity,cases[i].early,cases[i].step_error,cases[i].final_error,cases[i].value_error,cases[i].inverse_error);
    return 5;
}

#undef puts
#undef printf
#include "c_window_queries_cases.h"

int mako_sql_check_window_queries(const char *catalog_name, const char *group) {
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
