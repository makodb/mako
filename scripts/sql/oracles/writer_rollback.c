/* SQLite's buffered RETURNING rows survive rollback of their writes. */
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
static void rows(sqlite3 *db, int first) {
    sqlite3_stmt *stmt = prepare(db, "SELECT v FROM t ORDER BY id");
    for (int i = 0; i < 3; ++i) {
        assert(sqlite3_step(stmt) == SQLITE_ROW);
        assert(sqlite3_column_int(stmt, 0) == (i == 0 ? first : (i + 1) * 10));
    }
    assert(sqlite3_step(stmt) == SQLITE_DONE);
    assert(sqlite3_finalize(stmt) == SQLITE_OK);
}
int main(void) {
    assert(sqlite3_libversion_number() == 3050004);
    for (int schema = 0; schema < 2; ++schema) {
        for (int savepoint = 0; savepoint < 2; ++savepoint) {
            for (int finish = 0; finish < 3; ++finish) {
                sqlite3 *db = NULL;
                assert(sqlite3_open(":memory:", &db) == SQLITE_OK);
                sqlite3_extended_result_codes(db, 1);
                exec(db, "CREATE TABLE t(id INTEGER PRIMARY KEY,v INTEGER);"
                         "INSERT INTO t VALUES(1,10),(2,20),(3,30);"
                         "BEGIN; UPDATE t SET v=11 WHERE id=1; SAVEPOINT s");
                if (schema) exec(db, "CREATE TABLE other(x)");
                sqlite3_stmt *writer = prepare(db,
                    "UPDATE t SET v=v+1 WHERE id>=2 RETURNING id,v");
                assert(sqlite3_step(writer) == SQLITE_ROW);
                assert(sqlite3_column_int(writer, 0) == 2);
                assert(sqlite3_column_int(writer, 1) == 21);
                exec(db, savepoint ? "ROLLBACK TO s" : "ROLLBACK");
                assert(sqlite3_get_autocommit(db) == !savepoint);
                rows(db, savepoint ? 11 : 10);
                assert(sqlite3_exec(db, "SAVEPOINT blocked", NULL, NULL, NULL) == SQLITE_BUSY);
                if (savepoint) {
                    assert(sqlite3_exec(db, "COMMIT", NULL, NULL, NULL) == SQLITE_BUSY);
                }
                if (finish == 0) {
                    assert(sqlite3_step(writer) == SQLITE_ROW);
                    assert(sqlite3_column_int(writer, 0) == 3);
                    assert(sqlite3_column_int(writer, 1) == 31);
                    assert(sqlite3_step(writer) == SQLITE_DONE);
                }
                if (finish == 1) assert(sqlite3_reset(writer) == SQLITE_OK);
                assert(sqlite3_finalize(writer) == SQLITE_OK);
                rows(db, savepoint ? 11 : 10);
                sqlite3_stmt *counts = prepare(db, "SELECT changes(),total_changes()");
                assert(sqlite3_step(counts) == SQLITE_ROW);
                assert(sqlite3_column_int(counts, 0) == 2);
                assert(sqlite3_column_int(counts, 1) == 6);
                assert(sqlite3_finalize(counts) == SQLITE_OK);
                exec(db, "UPDATE t SET v=35 WHERE id=3");
                if (savepoint) exec(db, "COMMIT");
                assert(sqlite3_close(db) == SQLITE_OK);
                printf("PASS schema=%d savepoint=%d finish=%d\n", schema, savepoint, finish);
            }
        }
    }
    for (int savepoint = 0; savepoint < 2; ++savepoint) {
        for (int prior = 0; prior < 2; ++prior) {
            sqlite3 *db = NULL;
            assert(sqlite3_open(":memory:", &db) == SQLITE_OK);
            exec(db, "PRAGMA foreign_keys=ON; CREATE TABLE p(id INTEGER PRIMARY KEY);"
                     "INSERT INTO p VALUES(1);"
                     "CREATE TABLE c(id INTEGER PRIMARY KEY,pid INTEGER REFERENCES p(id) DEFERRABLE INITIALLY DEFERRED);"
                     "CREATE TABLE audit(id INTEGER);"
                     "CREATE TRIGGER inserted AFTER INSERT ON c BEGIN INSERT INTO audit VALUES(new.id); END; BEGIN");
            exec(db, prior ? "INSERT INTO c VALUES(1,77)" : "INSERT INTO c VALUES(1,1)");
            exec(db, "SAVEPOINT s");
            sqlite3_stmt *writer = prepare(db, "INSERT INTO c VALUES(2,99),(3,100) RETURNING id");
            assert(sqlite3_step(writer) == SQLITE_ROW);
            exec(db, savepoint ? "ROLLBACK TO s" : "ROLLBACK");
            assert(sqlite3_finalize(writer) == SQLITE_OK);
            if (savepoint) {
                if (prior) {
                    assert(sqlite3_exec(db, "COMMIT", NULL, NULL, NULL) == SQLITE_CONSTRAINT);
                    assert(!sqlite3_get_autocommit(db));
                    exec(db, "INSERT INTO p VALUES(77)");
                }
                exec(db, "COMMIT");
            }
            sqlite3_stmt *counts = prepare(db, "SELECT (SELECT count(*) FROM c),(SELECT count(*) FROM audit)");
            assert(sqlite3_step(counts) == SQLITE_ROW);
            assert(sqlite3_column_int(counts, 0) == savepoint);
            assert(sqlite3_column_int(counts, 1) == savepoint);
            assert(sqlite3_finalize(counts) == SQLITE_OK);
            assert(sqlite3_close(db) == SQLITE_OK);
            printf("PASS trigger/fk savepoint=%d prior_violation=%d\n", savepoint, prior);
        }
    }
    printf("SQLite %s %s\n", sqlite3_libversion(), sqlite3_sourceid());
}
