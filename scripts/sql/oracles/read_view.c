/* SQLite oracle for when a read transaction fixes and releases its view. */
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include "sqlite3.h"

static void exec(sqlite3 *db, const char *sql) {
    int rc = sqlite3_exec(db, sql, NULL, NULL, NULL);
    if (rc != SQLITE_OK) {
        fprintf(stderr, "%s: %s (%d)\n", sql, sqlite3_errmsg(db), rc);
        abort();
    }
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
    sqlite3 *reader = NULL, *writer = NULL;
    assert(argc == 2);
    fprintf(stderr, "read-view fixture: %s\n", argv[1]);
    assert(sqlite3_libversion_number() == 3050004);
    assert(sqlite3_open(argv[1], &writer) == SQLITE_OK);
    exec(writer, "PRAGMA journal_mode=WAL;"
                 "CREATE TABLE a(v); CREATE TABLE b(v);"
                 "INSERT INTO a VALUES(0); INSERT INTO b VALUES(0)");
    assert(sqlite3_open(argv[1], &reader) == SQLITE_OK);
    assert(sqlite3_extended_result_codes(reader, 1) == SQLITE_OK);

    exec(reader, "BEGIN");
    assert(scalar(reader, "SELECT v FROM a") == 0);
    exec(writer, "UPDATE b SET v=1");
    assert(scalar(reader, "SELECT v FROM b") == 0);
    exec(reader, "COMMIT");
    assert(scalar(reader, "SELECT v FROM b") == 1);
    puts("PASS: an unread table shares the first read's snapshot until COMMIT");

    exec(reader, "BEGIN");
    assert(scalar(reader, "SELECT v FROM a") == 0);
    exec(writer, "BEGIN; UPDATE a SET v=2; UPDATE b SET v=2; COMMIT");
    assert(scalar(reader, "SELECT v FROM b") == 1);
    exec(reader, "COMMIT");
    puts("PASS: a cross-table writer cannot produce a mixed read prefix");

    exec(reader, "BEGIN DEFERRED");
    exec(writer, "UPDATE b SET v=3");
    assert(scalar(reader, "SELECT v FROM b") == 3);
    exec(reader, "ROLLBACK");
    puts("PASS: BEGIN DEFERRED alone does not establish the read snapshot");

    exec(reader, "BEGIN");
    assert(scalar(reader, "SELECT v FROM a") == 2);
    exec(writer, "UPDATE b SET v=4");
    assert(sqlite3_exec(reader, "UPDATE a SET v=5", NULL, NULL, NULL)
           == SQLITE_BUSY_SNAPSHOT);
    assert(sqlite3_get_autocommit(reader) == 0);
    assert(scalar(reader, "SELECT v FROM b") == 3);
    exec(reader, "ROLLBACK");
    puts("PASS: stale snapshot upgrade fails and retains the read transaction");

    assert(sqlite3_close(reader) == SQLITE_OK);
    assert(sqlite3_close(writer) == SQLITE_OK);
    printf("SQLite %s %s\n", sqlite3_libversion(), sqlite3_sourceid());
    return 0;
}
