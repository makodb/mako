/* SQLite oracle for finalizing a partially consumed RETURNING result. */
#include <assert.h>
#include <stdio.h>
#include "sqlite3.h"

int main(void) {
    sqlite3 *db = NULL;
    sqlite3_stmt *stmt = NULL;
    assert(sqlite3_libversion_number() == 3050004);
    assert(sqlite3_open(":memory:", &db) == SQLITE_OK);
    assert(sqlite3_exec(db,
        "CREATE TABLE items(id INTEGER PRIMARY KEY);"
        "BEGIN; INSERT INTO items VALUES(1);", NULL, NULL, NULL) == SQLITE_OK);
    assert(sqlite3_prepare_v2(db,
        "INSERT INTO items VALUES(2),(3) RETURNING id", -1, &stmt, NULL) == SQLITE_OK);
    assert(sqlite3_step(stmt) == SQLITE_ROW);
    assert(sqlite3_finalize(stmt) == SQLITE_OK);
    assert(sqlite3_get_autocommit(db) == 0);
    assert(sqlite3_exec(db, "COMMIT", NULL, NULL, NULL) == SQLITE_OK);
    assert(sqlite3_prepare_v2(db,
        "SELECT count(*), sum(id) FROM items", -1, &stmt, NULL) == SQLITE_OK);
    assert(sqlite3_step(stmt) == SQLITE_ROW);
    assert(sqlite3_column_int(stmt, 0) == 3);
    assert(sqlite3_column_int(stmt, 1) == 6);
    assert(sqlite3_step(stmt) == SQLITE_DONE);
    assert(sqlite3_finalize(stmt) == SQLITE_OK);
    assert(sqlite3_close(db) == SQLITE_OK);
    printf("SQLite %s %s\n", sqlite3_libversion(), sqlite3_sourceid());
    puts("PASS: finalizing RETURNING keeps completed writes in the transaction");
    return 0;
}
