#include "sqlite3.h"
#include <assert.h>
#include <stdarg.h>
#include <stdio.h>
#include <string.h>

typedef struct {
    const char *name, *sql;
    int prepare, terminal;
    const char *rows;
    int calls; /* -1: this reference recorded rows and codes, not callback counts. */
} Step;
typedef struct {
    const char *setup;
    int flags, trusted, mode, restore_before;
    const Step *steps;
    unsigned count;
} Scenario;
typedef struct {
    const char *name;
    const Scenario *scenarios;
    const unsigned *indices;
    size_t count;
} AccessSuite;
#include "c_function_access_cases.h"

static int calls;
static void scalar(sqlite3_context *ctx, int argc, sqlite3_value **argv) {
    assert(argc == 1);
    calls++;
    sqlite3_result_int(ctx, sqlite3_value_int(argv[0]) + 10);
}
static sqlite3 *open_db(const char *name, int flags) {
    sqlite3 *db = NULL;
    assert(sqlite3_open(name, &db) == SQLITE_OK);
    assert(sqlite3_create_function_v2(db, "f", 1, SQLITE_UTF8 | flags,
        NULL, scalar, NULL, NULL, NULL) == SQLITE_OK);
    return db;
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
    int before_calls = calls;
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
    int observed_calls = step->calls < 0 ? -1 : calls - before_calls;
    int pass = prepared == step->prepare && code == step->terminal && !strcmp(rows, step->rows) && observed_calls == step->calls;
    printf("{\"name\":\"%s\",\"prepare\":%d,\"terminal\":%d,\"rows\":%s,\"calls\":%d,\"pass\":%d}\n",
        step->name, prepared, code, rows, observed_calls, pass);
    fflush(stdout);
    if (!pass) fprintf(stderr, "%s: expected %d/%d %s, got %d/%d %s: %s\n",
        step->sql, step->prepare, step->terminal, step->rows, prepared, code, rows, sqlite3_errmsg(db));
    if (!pass) fprintf(stderr, "callback calls: expected %d, got %d\n", step->calls, calls - before_calls);
    sqlite3_finalize(stmt);
    assert(pass);
}

static void set_trust(sqlite3 *db, int trusted) {
#ifdef MAKO_TEST_TRUSTED_CONFIG
    int result = -1;
    assert(sqlite3_db_config(db, SQLITE_DBCONFIG_TRUSTED_SCHEMA, trusted, &result) == SQLITE_OK);
    assert(result == trusted);
#else
    execute(db, trusted ? "PRAGMA trusted_schema=ON" : "PRAGMA trusted_schema=OFF");
#endif
}

static void check_scenarios(const char *name, const Scenario *scenarios, size_t count) {
    for (size_t n = 0; n < count; n++) {
        const Scenario *scenario = &scenarios[n];
        sqlite3 *db = open_db(name, scenario->mode ? SQLITE_DETERMINISTIC : scenario->flags);
        if (scenario->mode == 0)
            set_trust(db, scenario->trusted);
        execute(db, scenario->setup);
        if (scenario->mode == 2) {
            assert(sqlite3_close(db) == SQLITE_OK);
            db = open_db(name, scenario->flags);
        } else if (scenario->mode == 1) {
            assert(sqlite3_create_function_v2(db, "f", 1, SQLITE_UTF8 | scenario->flags,
                NULL, scalar, NULL, NULL, NULL) == SQLITE_OK);
        }
        if (scenario->mode != 0)
            set_trust(db, scenario->trusted);
        for (unsigned i = 0; i < scenario->count; i++) {
            if ((int)i == scenario->restore_before) set_trust(db, 1);
            query(db, &scenario->steps[i]);
        }
        assert(sqlite3_create_function_v2(db, "f", 1, SQLITE_UTF8 | SQLITE_DETERMINISTIC,
            NULL, scalar, NULL, NULL, NULL) == SQLITE_OK);
        set_trust(db, 1);
        execute(db, "DROP VIEW IF EXISTS main.v; DROP VIEW IF EXISTS temp.v;"
            "DROP TABLE IF EXISTS main.g; DROP TABLE IF EXISTS temp.g;"
            "DROP TABLE IF EXISTS main.t; DROP TABLE IF EXISTS temp.t;"
            "DROP TABLE IF EXISTS main.p; DROP TABLE IF EXISTS temp.p");
        assert(sqlite3_close(db) == SQLITE_OK);
    }
}
int mako_sql_check_function_access(const char *name, const char *suite) {
    for (size_t i = 0; i < sizeof access_suites / sizeof access_suites[0]; i++) {
        const AccessSuite *group = &access_suites[i];
        if (strcmp(suite, group->name)) continue;
        for (size_t j = 0; j < group->count; j++) {
            unsigned index = group->indices ? group->indices[j] : (unsigned)j;
            check_scenarios(name, group->scenarios + index, 1);
        }
        return 0;
    }
    assert(!"unknown function access suite");
    return 0;
}

#ifdef MAKO_TEST_TRUSTED_CONFIG
int main(int argc, char **argv) {
    assert(argc == 3);
    return mako_sql_check_function_access(argv[2], argv[1]);
}
#endif
