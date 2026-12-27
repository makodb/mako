/* Shared C ABI regression, also compared against the pinned SQLite library. */
#include "sqlite3.h"
#include <assert.h>
#include <inttypes.h>
#include <limits.h>
#include <stdint.h>
#include <stdio.h>

int mako_sql_check_scalar_abi(sqlite3 *db) {
    int failed = 0;
    sqlite3_stmt *stmt = NULL;
    assert(sqlite3_prepare_v2(db, "SELECT ?1", -1, &stmt, NULL) == SQLITE_OK);
    const int values[] = {-1, INT_MIN, INT_MAX, 0};
    for (unsigned i = 0; i < sizeof(values)/sizeof(values[0]); ++i) {
        assert(sqlite3_bind_int(stmt, 1, values[i]) == SQLITE_OK);
        assert(sqlite3_step(stmt) == SQLITE_ROW);
        sqlite3_int64 actual = sqlite3_column_int64(stmt, 0);
        int pass = actual == values[i];
        failed += !pass;
        printf("{\"case\":\"bind_int\",\"input\":%d,\"actual\":%" PRId64 ",\"pass\":%s}\n", values[i], (int64_t)actual, pass ? "true" : "false");
        assert(sqlite3_reset(stmt) == SQLITE_OK);
    }
    const sqlite3_int64 wide_values[] = {INT64_MIN, INT64_MAX, INT64_C(4294967297)};
    for (unsigned i = 0; i < sizeof(wide_values)/sizeof(wide_values[0]); ++i) {
        assert(sqlite3_bind_int64(stmt, 1, wide_values[i]) == SQLITE_OK);
        assert(sqlite3_step(stmt) == SQLITE_ROW);
        sqlite3_int64 actual = sqlite3_column_int64(stmt, 0);
        int pass = actual == wide_values[i];
        failed += !pass;
        printf("{\"case\":\"bind_int64\",\"input\":%" PRId64 ",\"actual\":%" PRId64 ",\"pass\":%s}\n", (int64_t)wide_values[i], (int64_t)actual, pass ? "true" : "false");
        assert(sqlite3_reset(stmt) == SQLITE_OK);
    }
    assert(sqlite3_finalize(stmt) == SQLITE_OK);
    const sqlite3_uint64 sizes[] = {0, UINT64_C(4294967297), UINT64_MAX};
    for (unsigned i = 0; i < sizeof(sizes)/sizeof(sizes[0]); ++i) {
        void *value = sqlite3_malloc64(sizes[i]);
        int pass = value == NULL;
        failed += !pass;
        printf("{\"case\":\"malloc64\",\"input\":%" PRIu64 ",\"null\":%s,\"pass\":%s}\n", (uint64_t)sizes[i], value ? "false" : "true", pass ? "true" : "false");
        sqlite3_free(value);
    }
    void *small = sqlite3_malloc64(16);
    assert(small != NULL);
    for (unsigned i = 0; i < 16; ++i) ((unsigned char *)small)[i] = (unsigned char)i;
    sqlite3_free(small);
    assert(sqlite3_malloc(-1) == NULL);
    return failed != 0;
}
