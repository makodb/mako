/* Run the same projection cases through SQLite and the Mako C interface. */
#include "sqlite3.h"
#include <assert.h>
#include <stdarg.h>
#include <stdio.h>
#include <string.h>

typedef struct {
    const char *name, *sql;
    int flags, error, prepare, terminal;
    const char *rows;
    int calls;
} ProjectionCase;
typedef struct {
    const char *name;
    const ProjectionCase *cases;
    unsigned count;
} ProjectionSuite;
#include "c_projection_cases.h"

static int calls, return_error;
static void scalar(sqlite3_context *ctx, int argc, sqlite3_value **argv) {
    assert(argc == 1);
    calls++;
    if (return_error) sqlite3_result_error(ctx, "projection callback invoked", -1);
    else sqlite3_result_int(ctx, sqlite3_value_int(argv[0]) + 10);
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
static void query(sqlite3 *db, const ProjectionCase *step) {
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
    int observed_calls = calls - before_calls;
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

int mako_sql_check_projection(const char *name, const char *suite) {
    const ProjectionSuite *group = NULL;
    for (unsigned i = 0; i < sizeof projection_suites / sizeof projection_suites[0]; i++) {
        if (!strcmp(suite, projection_suites[i].name)) group = &projection_suites[i];
    }
    assert(group != NULL);
    sqlite3 *db = NULL;
    assert(sqlite3_open(name, &db) == SQLITE_OK);
    assert(sqlite3_exec(db, "CREATE TABLE t(x); INSERT INTO t VALUES(1),(2),(2)",
        NULL, NULL, NULL) == SQLITE_OK);
    for (unsigned i = 0; i < group->count; i++) {
        const ProjectionCase *step = &group->cases[i];
        return_error = step->error;
        assert(sqlite3_create_function_v2(db, "f", 1, SQLITE_UTF8 | step->flags,
            NULL, scalar, NULL, NULL, NULL) == SQLITE_OK);
        query(db, step);
    }
    assert(sqlite3_close(db) == SQLITE_OK);
    return 0;
}
