/* Sequential SQL oracle. Input is decimal byte length + newline + SQL bytes.
 * Output retains exact value types/bytes, primary result code and transaction
 * state after statement finalization. No errors are silently skipped. */
#include <assert.h>
#include <errno.h>
#include <inttypes.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "sqlite3.h"

static void hex(const void *bytes, int count) {
    const unsigned char *p = bytes;
    putchar('"');
    for (int i = 0; i < count; ++i) printf("%02x", p[i]);
    putchar('"');
}
static void value(sqlite3_stmt *stmt, int column) {
    switch (sqlite3_column_type(stmt, column)) {
    case SQLITE_NULL:
        printf("[\"null\",null]");
        break;
    case SQLITE_INTEGER:
        printf("[\"integer\",\"%" PRId64 "\"]", (int64_t)sqlite3_column_int64(stmt, column));
        break;
    case SQLITE_FLOAT: {
        double real = sqlite3_column_double(stmt, column);
        uint64_t bits;
        _Static_assert(sizeof(real) == sizeof(bits), "binary64 oracle");
        memcpy(&bits, &real, sizeof(bits));
        printf("[\"real\",\"%016" PRIx64 "\"]", bits);
        break;
    }
    case SQLITE_TEXT: {
        const void *text = sqlite3_column_text(stmt, column);
        printf("[\"text\",");
        hex(text, sqlite3_column_bytes(stmt, column));
        putchar(']');
        break;
    }
    case SQLITE_BLOB: {
        const void *blob = sqlite3_column_blob(stmt, column);
        printf("[\"blob\",");
        hex(blob, sqlite3_column_bytes(stmt, column));
        putchar(']');
        break;
    }
    default: abort();
    }
}
static void execute(sqlite3 *db, const char *sql, int length) {
    sqlite3_stmt *stmt = NULL;
    const char *tail = NULL;
    int rc = sqlite3_prepare_v2(db, sql, length, &stmt, &tail);
    printf("{\"rows\":[");
    int rows = 0;
    if (rc == SQLITE_OK && stmt) {
        /* Every protocol frame is exactly one statement, including triggers. */
        sqlite3_stmt *extra = NULL;
        assert(sqlite3_prepare_v2(db, tail, -1, &extra, NULL) == SQLITE_OK);
        assert(extra == NULL);
        while ((rc = sqlite3_step(stmt)) == SQLITE_ROW) {
            if (rows++) putchar(',');
            putchar('[');
            for (int col = 0; col < sqlite3_column_count(stmt); ++col) {
                if (col) putchar(',');
                value(stmt, col);
            }
            putchar(']');
        }
        if (rc == SQLITE_DONE) rc = SQLITE_OK;
    }
    int final = sqlite3_finalize(stmt);
    if (rc == SQLITE_OK) rc = final;
    printf("],\"rc\":%d,\"autocommit\":%s}\n", rc & 255,
           sqlite3_get_autocommit(db) ? "true" : "false");
    fflush(stdout);
}
int main(int argc, char **argv) {
    assert(argc == 1 || argc == 2);
    assert(sqlite3_libversion_number() == 3050004);
    sqlite3 *db = NULL;
    assert(sqlite3_open(":memory:", &db) == SQLITE_OK);
    if (argc == 2) {
        char *end = NULL;
        long limit = strtol(argv[1], &end, 10);
        assert(end && *end == '\0' && limit > 0 && limit <= 1000000000);
        sqlite3_limit(db, SQLITE_LIMIT_LENGTH, (int)limit);
    }
    printf("{\"version\":\"%s\",\"source_id\":\"%s\"}\n",
           sqlite3_libversion(), sqlite3_sourceid());
    char header[64];
    while (fgets(header, sizeof(header), stdin)) {
        char *end = NULL;
        errno = 0;
        unsigned long length = strtoul(header, &end, 10);
        assert(!errno && end != header && *end == '\n' && end[1] == '\0');
        assert(length > 0 && length <= 32UL * 1024 * 1024);
        char *sql = malloc(length + 1);
        assert(sql);
        assert(fread(sql, 1, length, stdin) == length);
        sql[length] = '\0';
        execute(db, sql, (int)length);
        free(sql);
    }
    assert(!ferror(stdin));
    assert(sqlite3_close(db) == SQLITE_OK);
    return 0;
}
