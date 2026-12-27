/* SQLite oracle for transaction state and overlapping statement lifetimes. */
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
static sqlite3_stmt *prepare(sqlite3 *db, const char *sql) {
    sqlite3_stmt *stmt = NULL;
    assert(sqlite3_prepare_v2(db, sql, -1, &stmt, NULL) == SQLITE_OK);
    return stmt;
}
static int scalar(sqlite3 *db, const char *sql) {
    sqlite3_stmt *stmt = prepare(db, sql);
    assert(sqlite3_step(stmt) == SQLITE_ROW);
    int value = sqlite3_column_int(stmt, 0);
    assert(sqlite3_step(stmt) == SQLITE_DONE);
    assert(sqlite3_finalize(stmt) == SQLITE_OK);
    return value;
}
int main(int argc, char **argv) {
    assert(argc == 2);
    fprintf(stderr, "transaction-state fixture: %s\n", argv[1]);
    sqlite3 *a = NULL, *b = NULL;
    assert(sqlite3_libversion_number() == 3050004);
    assert(sqlite3_open(argv[1], &a) == SQLITE_OK);
    exec(a, "PRAGMA journal_mode=WAL; CREATE TABLE t(k INTEGER PRIMARY KEY, v INTEGER UNIQUE); INSERT INTO t VALUES(1,10),(2,20)");
    assert(sqlite3_open(argv[1], &b) == SQLITE_OK);
    sqlite3_extended_result_codes(a, 1);
    sqlite3_extended_result_codes(b, 1);

    exec(a, "SAVEPOINT before_read");
    assert(sqlite3_txn_state(a, "main") == SQLITE_TXN_NONE);
    exec(b, "UPDATE t SET v=11 WHERE k=1");
    assert(scalar(a, "SELECT v FROM t WHERE k=1") == 11);
    exec(b, "UPDATE t SET v=12 WHERE k=1");
    exec(a, "ROLLBACK TO before_read");
    assert(scalar(a, "SELECT v FROM t WHERE k=1") == 11);
    exec(a, "RELEASE before_read");
    assert(scalar(a, "SELECT v FROM t WHERE k=1") == 12);
    puts("PASS lazy savepoint and retained snapshot after rollback-to");

    exec(a, "BEGIN IMMEDIATE");
    assert(sqlite3_txn_state(a, "main") == SQLITE_TXN_WRITE);
    assert(sqlite3_exec(b, "BEGIN IMMEDIATE", NULL, NULL, NULL) == SQLITE_BUSY);
    assert(sqlite3_get_autocommit(b) == 1);
    assert(scalar(b, "SELECT v FROM t WHERE k=1") == 12);
    assert(sqlite3_exec(b, "UPDATE t SET v=13 WHERE k=1", NULL, NULL, NULL) == SQLITE_BUSY);
    exec(a, "ROLLBACK");
    puts("PASS immediate writer reservation excludes writers and permits readers");

    exec(a, "BEGIN; UPDATE t SET v=13 WHERE k=1");
    assert(sqlite3_exec(a, "UPDATE t SET v=13", NULL, NULL, NULL) == SQLITE_CONSTRAINT_UNIQUE);
    assert(sqlite3_get_autocommit(a) == 0);
    assert(scalar(a, "SELECT v FROM t WHERE k=1") == 13);
    assert(scalar(a, "SELECT v FROM t WHERE k=2") == 20);
    exec(a, "COMMIT");
    puts("PASS statement failure retains preceding writes and transaction");

    sqlite3_stmt *reader = prepare(a, "SELECT k,v FROM t ORDER BY k");
    assert(sqlite3_step(reader) == SQLITE_ROW);
    assert(sqlite3_get_autocommit(a) == 1);
    exec(a, "INSERT INTO t VALUES(3,30)");
    assert(scalar(b, "SELECT count(*) FROM t WHERE k=3") == 1);
    assert(sqlite3_txn_state(a, "main") == SQLITE_TXN_READ);
    exec(b, "UPDATE t SET v=21 WHERE k=2");
    assert(sqlite3_step(reader) == SQLITE_ROW);
    assert(sqlite3_column_int(reader, 1) == 20);
    assert(scalar(a, "SELECT v FROM t WHERE k=2") == 20);
    assert(sqlite3_step(reader) == SQLITE_ROW);
    assert(sqlite3_column_int(reader, 0) == 3);
    assert(sqlite3_step(reader) == SQLITE_DONE);
    assert(sqlite3_finalize(reader) == SQLITE_OK);
    assert(scalar(a, "SELECT v FROM t WHERE k=2") == 21);
    puts("PASS autocommit writer publishes while same-connection SELECT is active");

    exec(a, "BEGIN");
    reader = prepare(a, "SELECT k,v FROM t ORDER BY k");
    assert(sqlite3_step(reader) == SQLITE_ROW);
    exec(a, "COMMIT");
    assert(sqlite3_get_autocommit(a) == 1);
    exec(b, "UPDATE t SET v=22 WHERE k=2");
    assert(sqlite3_step(reader) == SQLITE_ROW);
    assert(sqlite3_column_int(reader, 1) == 21);
    assert(scalar(a, "SELECT v FROM t WHERE k=2") == 21);
    assert(sqlite3_finalize(reader) == SQLITE_OK);
    assert(scalar(a, "SELECT v FROM t WHERE k=2") == 22);
    puts("PASS commit with open read cursor retains that cursor's snapshot");

    exec(a, "BEGIN");
    reader = prepare(a, "SELECT k,v FROM t ORDER BY k");
    assert(sqlite3_step(reader) == SQLITE_ROW);
    exec(a, "ROLLBACK");
    assert(sqlite3_get_autocommit(a) == 1);
    assert(sqlite3_txn_state(a, "main") == SQLITE_TXN_READ);
    exec(b, "UPDATE t SET v=23 WHERE k=2");
    assert(sqlite3_step(reader) == SQLITE_ROW);
    assert(sqlite3_column_int(reader, 1) == 22);
    assert(scalar(a, "SELECT v FROM t WHERE k=2") == 22);
    assert(sqlite3_finalize(reader) == SQLITE_OK);
    assert(scalar(a, "SELECT v FROM t WHERE k=2") == 23);
    puts("PASS explicit read-only rollback retains active cursor and original view");

    exec(a, "BEGIN");
    sqlite3_stmt *writer = prepare(a, "INSERT INTO t VALUES(4,40),(5,50) RETURNING k");
    assert(sqlite3_step(writer) == SQLITE_ROW);
    assert(sqlite3_exec(a, "COMMIT", NULL, NULL, NULL) == SQLITE_BUSY);
    assert(sqlite3_get_autocommit(a) == 0);
    assert(sqlite3_finalize(writer) == SQLITE_OK);
    exec(a, "COMMIT");
    assert(scalar(b, "SELECT count(*) FROM t WHERE k>=4") == 2);
    puts("PASS busy commit retains unfinished RETURNING transaction");

    exec(a, "CREATE TABLE failed(k INTEGER PRIMARY KEY, v INTEGER UNIQUE); INSERT INTO failed VALUES(1,10),(2,20)");
    reader = prepare(a, "SELECT k,v FROM failed ORDER BY k");
    assert(sqlite3_step(reader) == SQLITE_ROW);
    assert(sqlite3_exec(a, "INSERT INTO failed VALUES(3,30),(4,20)", NULL, NULL, NULL) == SQLITE_CONSTRAINT_UNIQUE);
    assert(sqlite3_txn_state(a, "main") == SQLITE_TXN_READ);
    assert(scalar(b, "SELECT count(*) FROM failed") == 2);
    exec(b, "UPDATE failed SET v=21 WHERE k=2");
    assert(sqlite3_step(reader) == SQLITE_ROW);
    assert(sqlite3_column_int(reader, 1) == 20);
    assert(scalar(a, "SELECT v FROM failed WHERE k=2") == 20);
    assert(sqlite3_finalize(reader) == SQLITE_OK);
    assert(scalar(a, "SELECT v FROM failed WHERE k=2") == 21);
    puts("PASS failed autocommit writer preserves sibling reader and discards partial writes");

    exec(a, "CREATE TABLE lazy_schema(k INTEGER PRIMARY KEY); INSERT INTO lazy_schema VALUES(1); SAVEPOINT before_schema");
    exec(b, "ALTER TABLE lazy_schema ADD COLUMN v INTEGER DEFAULT 7");
    assert(scalar(a, "SELECT v FROM lazy_schema") == 7);
    exec(a, "ROLLBACK TO before_schema");
    assert(scalar(a, "SELECT v FROM lazy_schema") == 7);
    exec(a, "RELEASE before_schema");
    puts("PASS first read after savepoint observes newly committed schema");

    exec(a, "CREATE TABLE prepared_schema(k INTEGER PRIMARY KEY); INSERT INTO prepared_schema VALUES(1); SAVEPOINT before_prepare");
    reader = prepare(a, "SELECT * FROM prepared_schema");
    assert(sqlite3_txn_state(a, "main") == SQLITE_TXN_NONE);
    exec(b, "ALTER TABLE prepared_schema ADD COLUMN v INTEGER DEFAULT 8");
    assert(sqlite3_step(reader) == SQLITE_ROW);
    assert(sqlite3_column_count(reader) == 2);
    assert(sqlite3_column_int(reader, 1) == 8);
    assert(sqlite3_finalize(reader) == SQLITE_OK);
    exec(a, "ROLLBACK TO before_prepare");
    assert(scalar(a, "SELECT v FROM prepared_schema") == 8);
    exec(a, "RELEASE before_prepare");
    puts("PASS prepare before first access does not fix snapshot or savepoint schema");

    exec(a, "CREATE TABLE reprepare(k INTEGER PRIMARY KEY, v INTEGER); INSERT INTO reprepare VALUES(1,10),(2,20)");
    sqlite3_stmt *old_prepared = prepare(a, "SELECT * FROM reprepare ORDER BY k");
    exec(b, "ALTER TABLE reprepare ADD COLUMN extra INTEGER DEFAULT 7");
    reader = prepare(a, "SELECT * FROM reprepare ORDER BY k");
    assert(sqlite3_step(reader) == SQLITE_ROW);
    exec(b, "UPDATE reprepare SET v=21 WHERE k=2");
    assert(sqlite3_step(old_prepared) == SQLITE_ROW);
    assert(sqlite3_column_count(old_prepared) == 3);
    assert(sqlite3_step(old_prepared) == SQLITE_ROW);
    assert(sqlite3_column_int(old_prepared, 1) == 20);
    assert(sqlite3_finalize(old_prepared) == SQLITE_OK);
    assert(sqlite3_step(reader) == SQLITE_ROW);
    assert(sqlite3_column_int(reader, 1) == 20);
    assert(sqlite3_finalize(reader) == SQLITE_OK);
    assert(scalar(a, "SELECT v FROM reprepare WHERE k=2") == 21);
    puts("PASS reprepare joins an existing reader without replacing its snapshot");
    assert(sqlite3_close(a) == SQLITE_OK);
    assert(sqlite3_close(b) == SQLITE_OK);
    printf("SQLite %s %s\n", sqlite3_libversion(), sqlite3_sourceid());
}
