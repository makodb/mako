/* Each fixture compares complete observations with the pinned SQLite oracle. */
#ifndef MAKO_C_WINDOW_FIXTURE_H
#define MAKO_C_WINDOW_FIXTURE_H
#include <assert.h>
#include <stdarg.h>
#include <stdio.h>
#include <string.h>

static const char *window_catalog;
static char window_observation[65536];
static size_t window_observation_size;

/* Keep the database diagnostic before a setup assertion aborts the consumer. */
static inline int window_exec_setup(sqlite3 *db, const char *sql) {
    char *message = NULL;
    int rc = sqlite3_exec(db, sql, NULL, NULL, &message);
    if (rc != SQLITE_OK)
        fprintf(stderr, "window fixture setup: rc=%d extended=%d error=%s\n",
                rc, sqlite3_extended_errcode(db), message ? message : sqlite3_errmsg(db));
    sqlite3_free(message);
    return rc;
}

static void window_append(const char *format, ...) {
    va_list args;
    va_start(args, format);
    int n = vsnprintf(window_observation + window_observation_size,
                      sizeof window_observation - window_observation_size,
                      format, args);
    va_end(args);
    assert(n >= 0 && (size_t)n < sizeof window_observation - window_observation_size);
    window_observation_size += (size_t)n;
}

static int window_check(const char *name, const char *expected, int result) {
    int pass = result == 0 && !strcmp(window_observation, expected);
    if (!pass)
        fprintf(stderr, "%s: result %d\nexpected %sactual %s",
                name, result, expected, window_observation);
    const char *line = window_observation;
    while (*line) {
        const char *end = strchr(line, '\n');
        assert(end && end > line && end[-1] == '}');
        fwrite(line, 1, (size_t)(end - line - 1), stdout);
        fprintf(stdout, ",\"pass\":%d}\n", pass);
        line = end + 1;
    }
    fflush(stdout);
    return !pass;
}

typedef struct {
    const char *group, *name;
    int argc;
    const char *args[6];
    const char *expected;
} WindowFixtureCase;
#endif
