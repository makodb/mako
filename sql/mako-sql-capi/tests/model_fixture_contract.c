#include <sqlite3.h>
#include <assert.h>
#include <stdio.h>
#include <string.h>

static void execute(sqlite3 *db, const char *sql) {
    int rc = sqlite3_exec(db, sql, NULL, NULL, NULL);
    if (rc != SQLITE_OK) fprintf(stderr, "%s: %s\n", sql, sqlite3_errmsg(db));
    assert(rc == SQLITE_OK);
}
static int scalar(sqlite3 *db, const char *sql) {
    sqlite3_stmt *stmt = NULL;
    assert(sqlite3_prepare_v2(db, sql, -1, &stmt, NULL) == SQLITE_OK);
    assert(sqlite3_step(stmt) == SQLITE_ROW);
    int value = sqlite3_column_int(stmt, 0);
    assert(sqlite3_step(stmt) == SQLITE_DONE);
    assert(sqlite3_finalize(stmt) == SQLITE_OK);
    return value;
}
int main(int argc, char **argv) {
    assert(argc == 3);
    sqlite3 *a = NULL, *b = NULL, *first = NULL, *second = NULL;
    assert(sqlite3_open(argv[2], &a) == SQLITE_OK);
    if (!strcmp(argv[1], "unavailable")) {
        /* Deliberately accept any SQL result. The model harness must still
         * reject the unavailable recovery checkpoint contract at teardown. */
        sqlite3_exec(a, "PRAGMA wal_checkpoint", NULL, NULL, NULL);
    } else {
        assert(!strcmp(argv[1], "catalogs"));
        assert(sqlite3_open(argv[2], &b) == SQLITE_OK);
        assert(sqlite3_open(":memory:", &first) == SQLITE_OK);
        assert(sqlite3_open(":memory:", &second) == SQLITE_OK);
        execute(a, "CREATE TABLE t(n); INSERT INTO t VALUES(17)");
        assert(scalar(b, "SELECT n FROM t") == 17);
        execute(first, "CREATE TABLE t(n); INSERT INTO t VALUES(31)");
        execute(second, "CREATE TABLE t(n); INSERT INTO t VALUES(43)");
        assert(scalar(first, "SELECT n FROM t") == 31);
        assert(scalar(second, "SELECT n FROM t") == 43);
        char sql[4096];
        int size = snprintf(sql, sizeof(sql), "ATTACH '%s.aux' AS aux", argv[2]);
        assert(size > 0 && (size_t)size < sizeof(sql));
        execute(a, sql);
        execute(a, "CREATE TABLE aux.t(n); BEGIN; INSERT INTO t VALUES(99); INSERT INTO aux.t VALUES(99); ROLLBACK");
        assert(scalar(a, "SELECT sum(n) FROM t") == 17);
        assert(scalar(a, "SELECT count(*) FROM aux.t") == 0);
        assert(sqlite3_close(first) == SQLITE_OK);
        assert(sqlite3_close(second) == SQLITE_OK);
        assert(sqlite3_close(b) == SQLITE_OK);
    }
    assert(sqlite3_close(a) == SQLITE_OK);
    puts("{\"pass\":1}");
    return 0;
}
