/* Connection interruption, statement finalization and transaction state. */
#include <assert.h>
#include <stdio.h>
#include "sqlite3.h"

static void exec(sqlite3 *db, const char *sql) {
    assert(sqlite3_exec(db, sql, NULL, NULL, NULL) == SQLITE_OK);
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
    assert(sqlite3_finalize(stmt) == SQLITE_OK);
    return value;
}
static int interrupt_progress(void *unused) {
    (void)unused;
    return 1;
}
static void interrupt_index_operations(void) {
    puts("CASE indexed reader and RETURNING writer with pending schema changes");
    sqlite3 *db = NULL;
    assert(sqlite3_open(":memory:", &db) == SQLITE_OK);
    exec(db, "CREATE TABLE t(id INTEGER PRIMARY KEY,k TEXT NOT NULL,v INTEGER);"
             "CREATE UNIQUE INDEX t_k ON t(k);"
             "INSERT INTO t VALUES(1,'k001',10),(2,'k002',20),(3,'k003',30);"
             "BEGIN; UPDATE t SET k='kept',v=v+1 WHERE id=1; SAVEPOINT s");
    sqlite3_stmt *stmt = prepare(db, "SELECT id FROM t INDEXED BY t_k ORDER BY k");
    assert(sqlite3_step(stmt) == SQLITE_ROW);
    sqlite3_interrupt(db);
    assert(sqlite3_step(stmt) == SQLITE_INTERRUPT);
    assert(sqlite3_finalize(stmt) == SQLITE_INTERRUPT);
    assert(!sqlite3_get_autocommit(db));
    exec(db, "RELEASE s; COMMIT; BEGIN; CREATE TABLE discarded(v);"
             "INSERT INTO discarded VALUES(1); UPDATE t SET k='lost' WHERE id=1; SAVEPOINT s");
    stmt = prepare(db, "UPDATE t SET k='moved-' || k,v=v+100 WHERE id<=3 RETURNING id");
    assert(sqlite3_step(stmt) == SQLITE_ROW);
    sqlite3_interrupt(db);
    assert(sqlite3_step(stmt) == SQLITE_INTERRUPT);
    assert(sqlite3_finalize(stmt) == SQLITE_INTERRUPT);
    assert(sqlite3_get_autocommit(db));
    assert(sqlite3_exec(db, "ROLLBACK TO s", NULL, NULL, NULL) == SQLITE_ERROR);
    assert(scalar(db, "SELECT count(*) FROM sqlite_schema WHERE name='discarded'") == 0);
    exec(db, "INSERT INTO t VALUES(129,'lost',1290)");
    assert(scalar(db, "SELECT count(*) FROM t INDEXED BY t_k WHERE "
                      "(id,k,v) IN ((1,'kept',11),(2,'k002',20),(3,'k003',30),(129,'lost',1290))") == 4);
    assert(sqlite3_close(db) == SQLITE_OK);
    puts("PASS");
}
int main(void) {
    assert(sqlite3_libversion_number() == 3050004);
    setvbuf(stdout, NULL, _IONBF, 0);
    for (int manual = 0; manual < 2; ++manual) {
        for (int write = 0; write < 2; ++write) {
            for (int finish = 0; finish < 3; ++finish) {
                printf("CASE manual=%d write=%d finish=%d\n", manual, write, finish);
                sqlite3 *db = NULL;
                assert(sqlite3_open(":memory:", &db) == SQLITE_OK);
                exec(db, "CREATE TABLE t(id INTEGER PRIMARY KEY,v INTEGER);"
                         "INSERT INTO t VALUES(1,10),(2,20),(3,30)");
                if (manual) exec(db, "BEGIN; INSERT INTO t VALUES(99,99); SAVEPOINT s");
                sqlite3_stmt *stmt = prepare(db, write ?
                    "UPDATE t SET v=v+1 WHERE id<99 RETURNING id" :
                    "SELECT id FROM t ORDER BY id");
                assert(sqlite3_step(stmt) == SQLITE_ROW);
                sqlite3_interrupt(db);
                if (finish == 0) {
                    assert(sqlite3_step(stmt) == SQLITE_INTERRUPT);
                    assert(sqlite3_finalize(stmt) == SQLITE_INTERRUPT);
                } else {
                    if (finish == 1) assert(sqlite3_reset(stmt) == SQLITE_OK);
                    assert(sqlite3_finalize(stmt) == SQLITE_OK);
                }
                int rollback = write && finish == 0;
                int earlier = manual && !rollback;
                int kept = write && finish != 0;
                int changes = rollback ? 0 : write ? 3 : manual ? 1 : 3;
                assert(sqlite3_get_autocommit(db) == (!manual || rollback));
                assert(sqlite3_changes(db) == changes);
                assert(sqlite3_total_changes(db) == 3 + manual + 3 * kept);
                assert(scalar(db, "SELECT count(*) FROM t") == 3 + earlier);
                assert(scalar(db, "SELECT sum(v) FROM t") == 60 + 99 * earlier + 3 * kept);
                if (manual) {
                    if (rollback) {
                        assert(sqlite3_exec(db, "RELEASE s", NULL, NULL, NULL) == SQLITE_ERROR);
                    } else {
                        exec(db, "RELEASE s");
                    }
                }
                if (!sqlite3_get_autocommit(db)) exec(db, "COMMIT");
                sqlite3_interrupt(db);
                exec(db, "INSERT INTO t VALUES(100,100)");
                assert(sqlite3_close(db) == SQLITE_OK);
                puts("PASS");
            }
        }
    }
    for (int write = 0; write < 2; ++write) {
        printf("CASE progress write=%d\n", write);
        sqlite3 *db = NULL;
        assert(sqlite3_open(":memory:", &db) == SQLITE_OK);
        exec(db, "CREATE TABLE t(id INTEGER PRIMARY KEY); BEGIN; INSERT INTO t VALUES(1); SAVEPOINT s");
        sqlite3_stmt *stmt = prepare(db, write ? "INSERT INTO t VALUES(2)" : "SELECT id FROM t");
        sqlite3_progress_handler(db, 1, interrupt_progress, NULL);
        assert(sqlite3_step(stmt) == SQLITE_INTERRUPT);
        sqlite3_progress_handler(db, 0, NULL, NULL);
        assert(sqlite3_finalize(stmt) == SQLITE_INTERRUPT);
        assert(sqlite3_get_autocommit(db) == write);
        assert(scalar(db, "SELECT count(*) FROM t") == !write);
        if (!write) exec(db, "COMMIT");
        exec(db, "INSERT INTO t VALUES(3)");
        assert(sqlite3_close(db) == SQLITE_OK);
        puts("PASS");
    }
    interrupt_index_operations();
    puts("CASE old buffered writer and new explicit transaction");
    sqlite3 *db = NULL;
    assert(sqlite3_open(":memory:", &db) == SQLITE_OK);
    exec(db, "CREATE TABLE t(id INTEGER PRIMARY KEY); BEGIN");
    sqlite3_stmt *stmt = prepare(db, "INSERT INTO t VALUES(1),(2) RETURNING id");
    assert(sqlite3_step(stmt) == SQLITE_ROW);
    exec(db, "ROLLBACK; BEGIN");
    sqlite3_interrupt(db);
    assert(sqlite3_step(stmt) == SQLITE_INTERRUPT);
    assert(sqlite3_finalize(stmt) == SQLITE_INTERRUPT);
    assert(sqlite3_get_autocommit(db));
    assert(scalar(db, "SELECT count(*) FROM t") == 0);
    exec(db, "INSERT INTO t VALUES(3)");
    assert(sqlite3_close(db) == SQLITE_OK);
    puts("PASS");
    printf("SQLite %s %s\n", sqlite3_libversion(), sqlite3_sourceid());
}
