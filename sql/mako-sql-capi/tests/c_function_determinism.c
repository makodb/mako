#include "sqlite3.h"
#include <assert.h>
#include <stdarg.h>
#include <stdio.h>
#include <string.h>

typedef struct {
    const char *name, *sql;
    int prepare, terminal;
    const char *rows;
} Step;
typedef struct {
    const char *function;
    int arity, flags;
    const char *setup;
    const Step *steps;
    unsigned before, count;
} Scenario;
#include "c_function_determinism_cases.h"

static void scalar(sqlite3_context *ctx, int argc, sqlite3_value **argv) {
    sqlite3_result_int(ctx, (argc ? sqlite3_value_int(argv[0]) : 1) + 10);
}
static sqlite3 *open_db(const char *name) {
    sqlite3 *db = NULL;
    assert(sqlite3_open(name, &db) == SQLITE_OK);
    return db;
}
static void register_function(sqlite3 *db, const Scenario *scenario, int flags) {
    assert(sqlite3_create_function_v2(db, scenario->function, scenario->arity,
        SQLITE_UTF8 | (flags < 0 ? 0 : flags), NULL,
        flags < 0 ? NULL : scalar, NULL, NULL, NULL) == SQLITE_OK);
}
static void execute(sqlite3 *db, const char *sql) {
    int rc = sqlite3_exec(db, sql, NULL, NULL, NULL);
    if (rc != SQLITE_OK) fprintf(stderr, "%s: %d %s\n", sql, rc, sqlite3_errmsg(db));
    assert(rc == SQLITE_OK);
}
static void append(char **cursor, char *end, const char *format, ...) {
    va_list args;
    va_start(args, format);
    int n = vsnprintf(*cursor, (size_t)(end - *cursor), format, args);
    va_end(args);
    assert(n >= 0 && n < end - *cursor);
    *cursor += n;
}
static void json_string(char **cursor, char *end, const unsigned char *s) {
    append(cursor, end, "\"");
    for (; *s; s++) {
        if (*s == '"' || *s == '\\') append(cursor, end, "\\%c", *s);
        else if (*s < 32) append(cursor, end, "\\u%04x", *s);
        else append(cursor, end, "%c", *s);
    }
    append(cursor, end, "\"");
}
static void query(sqlite3 *db, const Step *step) {
    sqlite3_stmt *stmt = NULL;
    char rows[2048], *cursor = rows, *end = rows + sizeof rows;
    int prepared = sqlite3_prepare_v2(db, step->sql, -1, &stmt, NULL);
    int code = prepared, row_count = 0;
    append(&cursor, end, "[");
    if (prepared == SQLITE_OK) {
        while ((code = sqlite3_step(stmt)) == SQLITE_ROW) {
            append(&cursor, end, "%s[", row_count++ ? "," : "");
            for (int i = 0; i < sqlite3_column_count(stmt); i++) {
                if (i) append(&cursor, end, ",");
                const unsigned char *text = sqlite3_column_text(stmt, i);
                if (text) json_string(&cursor, end, text);
                else append(&cursor, end, "null");
            }
            append(&cursor, end, "]");
        }
    }
    append(&cursor, end, "]");
    int pass = prepared == step->prepare && code == step->terminal && !strcmp(rows, step->rows);
    printf("{\"name\":\"%s\",\"prepare\":%d,\"terminal\":%d,\"rows\":%s,\"pass\":%d}\n",
        step->name, prepared, code, rows, pass);
    fflush(stdout);
    if (!pass) fprintf(stderr, "%s: expected %d/%d %s, got %d/%d %s: %s\n",
        step->sql, step->prepare, step->terminal, step->rows, prepared, code, rows, sqlite3_errmsg(db));
    sqlite3_finalize(stmt);
    assert(pass);
}
static void cleanup(sqlite3 *db, const Scenario *scenario) {
    register_function(db, scenario, SQLITE_DETERMINISTIC);
    execute(db, "DROP TABLE IF EXISTS det_g; DROP TABLE IF EXISTS det_t; DROP TABLE IF EXISTS det_other");
    assert(sqlite3_close(db) == SQLITE_OK);
}
static void check_scenarios(const char *name, const char *suite, const Scenario *scenarios, size_t count) {
    for (size_t n = 0; n < count; n++) {
        const Scenario *scenario = &scenarios[n];
        sqlite3 *db = open_db(name);
        if (!strcmp(suite, "ddl")) {
            execute(db, scenario->setup);
            register_function(db, scenario, scenario->flags);
        } else {
            register_function(db, scenario, SQLITE_DETERMINISTIC);
            execute(db, scenario->setup);
            execute(db, "INSERT INTO det_t(x) VALUES(1)");
            if (!strcmp(suite, "reopen")) {
                assert(sqlite3_close(db) == SQLITE_OK);
                db = open_db(name);
                if (scenario->flags >= 0) register_function(db, scenario, scenario->flags);
            } else register_function(db, scenario, scenario->flags);
        }
        for (unsigned i = 0; i < scenario->count; i++) {
            if (i == scenario->before) {
                sqlite3 *other = open_db(name);
                register_function(other, scenario, SQLITE_DETERMINISTIC);
                execute(other, "CREATE TABLE det_other(x)");
                assert(sqlite3_close(other) == SQLITE_OK);
            }
            query(db, &scenario->steps[i]);
        }
        cleanup(db, scenario);
    }
}

typedef struct { const char *name; int value; } BasicExpected;
static const BasicExpected basic_expected[] = {
    {"install.f_det.1", 0},
    {"install.f_plain.1", 0},
    {"det.constant.prepare", 0},
    {"det.constant.terminal", 101},
    {"det.constant.rows", 3},
    {"det.constant.value", 123},
    {"det.constant.calls", 1},
    {"plain.constant.prepare", 0},
    {"plain.constant.terminal", 101},
    {"plain.constant.rows", 3},
    {"plain.constant.value", 456},
    {"plain.constant.calls", 3},
    {"det.index", 0},
    {"plain.index", 1},
    {"det.partial", 0},
    {"plain.partial", 1},
    {"det.generated", 0},
    {"plain.generated", 1},
    {"close", 0},
};
static unsigned basic_seen;
typedef struct { int calls; int result; } basic_Payload;
static void basic_scalar(sqlite3_context *ctx, int argc, sqlite3_value **argv) {
    (void)argc; (void)argv;
    basic_Payload *p = sqlite3_user_data(ctx);
    p->calls++;
    if (p->result == -9999) sqlite3_result_null(ctx);
    else sqlite3_result_int(ctx, p->result);
}
static void basic_observe(const char *name, int value) {
    assert(basic_seen < sizeof basic_expected / sizeof basic_expected[0]);
    const BasicExpected *expected = &basic_expected[basic_seen++];
    int pass = !strcmp(expected->name, name) && expected->value == value;
    printf("{\"name\":\"determinism.basic.%s\",\"value\":%d,\"pass\":%d}\n", name, value, pass);
    fflush(stdout);
    assert(pass);
}
static void basic_install(sqlite3 *db, const char *name, int argc, int flags, basic_Payload *p) {
    char label[160];
    snprintf(label, sizeof label, "install.%s.%d", name, argc);
    basic_observe(label, sqlite3_create_function_v2(db, name, argc, SQLITE_UTF8 | flags,
            p, basic_scalar, NULL, NULL, NULL));
}
static void basic_execute(sqlite3 *db, const char *name, const char *sql) {
    basic_observe(name, sqlite3_exec(db, sql, NULL, NULL, NULL));
}
static void basic_query(sqlite3 *db, const char *name, const char *sql, basic_Payload *p) {
    sqlite3_stmt *stmt = NULL;
    int rows = 0, value = -999, before = p ? p->calls : 0;
    int rc = sqlite3_prepare_v2(db, sql, -1, &stmt, NULL);
    char key[160];
    snprintf(key, sizeof key, "%s.prepare", name); basic_observe(key, rc);
    if (rc == SQLITE_OK) {
        while ((rc = sqlite3_step(stmt)) == SQLITE_ROW) {
            rows++;
            value = sqlite3_column_int(stmt, 0);
        }
    }
    snprintf(key, sizeof key, "%s.terminal", name); basic_observe(key, rc);
    snprintf(key, sizeof key, "%s.rows", name); basic_observe(key, rows);
    snprintf(key, sizeof key, "%s.value", name); basic_observe(key, value);
    snprintf(key, sizeof key, "%s.calls", name); basic_observe(key, p ? p->calls - before : 0);
    sqlite3_finalize(stmt);
}
static void basic(const char *name) {
    sqlite3 *db = open_db(name);
    execute(db, "CREATE TABLE det_t(x); INSERT INTO det_t VALUES(1),(2),(3)");
    basic_Payload a = {0,123}, b = {0,456};
    basic_seen = 0;
        basic_install(db, "f_det", 1, SQLITE_DETERMINISTIC, &a);
        basic_install(db, "f_plain", 1, 0, &b);
        basic_query(db, "det.constant", "SELECT f_det(5) FROM det_t", &a);
        basic_query(db, "plain.constant", "SELECT f_plain(5) FROM det_t", &b);
        basic_execute(db, "det.index", "CREATE INDEX det_idx ON det_t(f_det(x))");
        basic_execute(db, "plain.index", "CREATE INDEX plain_idx ON det_t(f_plain(x))");
        basic_execute(db, "det.partial", "CREATE INDEX det_partial ON det_t(x) WHERE f_det(x)>0");
        basic_execute(db, "plain.partial", "CREATE INDEX plain_partial ON det_t(x) WHERE f_plain(x)>0");
        basic_execute(db, "det.generated", "CREATE TABLE det_gd(x,y GENERATED ALWAYS AS (f_det(x)) STORED)");
        basic_execute(db, "plain.generated", "CREATE TABLE det_gp(x,y GENERATED ALWAYS AS (f_plain(x)) STORED)");

    execute(db, "DROP TABLE det_t; DROP TABLE det_gd");
    basic_observe("close", sqlite3_close(db));
    assert(basic_seen == sizeof basic_expected / sizeof basic_expected[0]);
}
/* A lookup failure refreshes a stale cache during prepare. A successful
 * lookup keeps SQLite's deferred schema check at step, even after a drop. */
static void lookup(const char *name) {
    sqlite3 *db = open_db(name);
    query(db, &lookup_steps[0]);
    query(db, &lookup_steps[1]);
    sqlite3 *peer = open_db(name);
    sqlite3_stmt *prepared = NULL;
    assert(sqlite3_prepare_v2(peer, "SELECT * FROM det_t", -1, &prepared, NULL) == SQLITE_OK);
    query(db, &lookup_steps[2]);
    query(db, &lookup_steps[3]);
    query(peer, &lookup_steps[4]);
    assert(sqlite3_step(prepared) == SQLITE_ROW);
    assert(sqlite3_column_int(prepared, 1) == 9);
    assert(sqlite3_reset(prepared) == SQLITE_OK);
    for (unsigned i = 5; i < 8; i++) query(db, &lookup_steps[i]);
    query(peer, &lookup_steps[8]);
    for (unsigned i = 9; i < 12; i++) query(db, &lookup_steps[i]);
    query(peer, &lookup_steps[12]);
    assert(sqlite3_step(prepared) == SQLITE_ROW);
    assert(sqlite3_column_int(prepared, 1) == 9);
    assert(sqlite3_finalize(prepared) == SQLITE_OK);
    assert(sqlite3_close(peer) == SQLITE_OK);
    execute(db, "DROP TABLE det_t");
    assert(sqlite3_close(db) == SQLITE_OK);
}
/* Failed loading of a newly added object must invalidate the schema used
 * by later table queries, while constant SQL remains available. Either a
 * registration change or another connection's DDL can repair the failure. */
static void failed_load(const char *name) {
    const Scenario scenario = {.function = "app_det", .arity = 1};
    for (unsigned repair = 0; repair < 2; repair++) {
        sqlite3 *db = open_db(name);
        register_function(db, &scenario, 0);
        execute(db, "CREATE TABLE det_t(x); INSERT INTO det_t VALUES(1); SELECT * FROM det_t");
        sqlite3 *other = open_db(name);
        register_function(other, &scenario, SQLITE_DETERMINISTIC);
        execute(other, "CREATE TABLE det_u(x,y AS (app_det(x)) STORED)");
        for (unsigned i = 0; i < 3; i++) query(db, &failed_load_steps[repair][i]);
        if (repair == 0) register_function(db, &scenario, SQLITE_DETERMINISTIC);
        else execute(other, "DROP TABLE det_u");
        for (unsigned i = 3; i < 6; i++) query(db, &failed_load_steps[repair][i]);
        assert(sqlite3_close(other) == SQLITE_OK);
        register_function(db, &scenario, SQLITE_DETERMINISTIC);
        execute(db, "DROP TABLE IF EXISTS det_u; DROP TABLE det_t");
        assert(sqlite3_close(db) == SQLITE_OK);
    }
}
int mako_sql_check_function_determinism(const char *name, const char *suite) {
    if (!strcmp(suite, "basic")) basic(name);
    else if (!strcmp(suite, "reopen")) check_scenarios(name, suite, reopen_scenarios, sizeof reopen_scenarios / sizeof reopen_scenarios[0]);
    else if (!strcmp(suite, "cached")) {
        check_scenarios(name, suite, cached_scenarios, sizeof cached_scenarios / sizeof cached_scenarios[0]);
        failed_load(name);
    }
    else if (!strcmp(suite, "ddl")) check_scenarios(name, suite, ddl_scenarios, sizeof ddl_scenarios / sizeof ddl_scenarios[0]);
    else if (!strncmp(suite, "ddl-", 4)) {
        size_t matched = 0;
        for (size_t n = 0; n < sizeof ddl_scenarios / sizeof ddl_scenarios[0]; n++) {
            if (strcmp(ddl_scenarios[n].function, suite + 4)) continue;
            /* Each scenario opens and cleans up its own connections and tables. */
            check_scenarios(name, "ddl", &ddl_scenarios[n], 1);
            matched++;
        }
        if (!matched) return 1;
    }
    else if (!strcmp(suite, "lookup")) lookup(name);
    else return 1;
    return 0;
}
