#include <assert.h>
#include <stdio.h>
#include <string.h>
#include "sqlite3.h"

static void run(sqlite3 *db, const char *sql) {
    int rc = sqlite3_exec(db, sql, 0, 0, 0);
    if (rc) fprintf(stderr, "%s: %d %s\n", sql, rc, sqlite3_errmsg(db));
    assert(rc == SQLITE_OK);
}
static int scalar(sqlite3 *db, const char *sql) {
    sqlite3_stmt *s = 0;
    assert(sqlite3_prepare_v2(db, sql, -1, &s, 0) == SQLITE_OK);
    assert(sqlite3_step(s) == SQLITE_ROW);
    int result = sqlite3_column_int(s, 0);
    assert(sqlite3_step(s) == SQLITE_DONE && sqlite3_finalize(s) == SQLITE_OK);
    return result;
}
static void readonly_error(sqlite3 *db, const char *sql) {
    assert(sqlite3_exec(db, sql, 0, 0, 0) == SQLITE_READONLY);
    assert(sqlite3_extended_errcode(db) == SQLITE_READONLY);
    assert(strcmp(sqlite3_errmsg(db), "attempt to write a readonly database") == 0);
    assert(sqlite3_db_readonly(db, "main") == 1);
}
static sqlite3 *open_database(const char *path, int readonly) {
    sqlite3 *db = 0;
    int flags = readonly ? SQLITE_OPEN_READONLY : SQLITE_OPEN_READWRITE | SQLITE_OPEN_CREATE;
    assert(sqlite3_open_v2(path, &db, flags, 0) == SQLITE_OK);
    assert(sqlite3_extended_result_codes(db, 1) == SQLITE_OK);
    return db;
}
int main(int argc, char **argv) {
    assert(argc == 2 && sqlite3_libversion_number() == 3050004);
    unsigned serial = 0, rejected = 0, histories = 0, cursors = 0;
    const char *modes[] = {"DEFERRED", "IMMEDIATE", "EXCLUSIVE"};
    const char *writes[] = {
        "INSERT INTO t VALUES(2,20)",
        "INSERT INTO t VALUES(2,20) RETURNING id",
        "UPDATE t SET v=v+1",
        "UPDATE t SET v=v+1 WHERE id=999",
        "DELETE FROM t WHERE id=999",
        "CREATE TABLE new_table(v)",
        "CREATE INDEX new_index ON t(id,v)",
        "ALTER TABLE t ADD COLUMN extra",
        "DROP INDEX t_v",
        "DROP TABLE t",
        "PRAGMA user_version=9",
        "PRAGMA application_id=9",
    };
    for (unsigned wal = 0; wal < 2; ++wal) {
        char *path = sqlite3_mprintf("%s-%u", argv[1], serial++);
        assert(path);
        sqlite3 *w = open_database(path, 0);
        run(w, wal ? "PRAGMA journal_mode=WAL" : "PRAGMA journal_mode=DELETE");
        run(w, "CREATE TABLE t(id INTEGER PRIMARY KEY,v INTEGER); CREATE INDEX t_v ON t(v); INSERT INTO t VALUES(1,10)");
        sqlite3 *ro = open_database(path, 1);
        run(ro, "PRAGMA query_only=ON; PRAGMA query_only=OFF");
        assert(scalar(ro, "PRAGMA query_only") == 0);
        for (unsigned i = 0; i < sizeof(writes)/sizeof(*writes); ++i) {
            readonly_error(ro, writes[i]);
            assert(sqlite3_get_autocommit(ro));
            ++rejected;
        }
        assert(scalar(ro, "SELECT v FROM t") == 10);
        assert(scalar(ro, "PRAGMA user_version") == 0);
        run(ro, "BEGIN; SAVEPOINT s; SELECT * FROM t");
        readonly_error(ro, "UPDATE t SET v=100");
        assert(!sqlite3_get_autocommit(ro));
        run(ro, "ROLLBACK TO s; RELEASE s; COMMIT");
        run(w, "UPDATE t SET v=11");
        assert(scalar(ro, "SELECT v FROM t") == 11);
        assert(sqlite3_close(ro) == SQLITE_OK);
        int value = 11;
        for (unsigned mode = 0; mode < 3; ++mode) for (unsigned read = 0; read < 2; ++read) {
            ro = open_database(path, 1);
            char *begin = sqlite3_mprintf("BEGIN %s", modes[mode]);
            assert(begin); run(ro, begin); sqlite3_free(begin);
            assert(sqlite3_txn_state(ro, "main") == (mode ? SQLITE_TXN_READ : SQLITE_TXN_NONE));
            if (read) assert(scalar(ro, "SELECT v FROM t") == value);
            run(w, "BEGIN IMMEDIATE; UPDATE t SET v=v+1");
            int captured = read || mode;
            if (!wal && captured) {
                assert(sqlite3_exec(w, "COMMIT", 0, 0, 0) == SQLITE_BUSY);
                assert(!sqlite3_get_autocommit(w));
                assert(scalar(ro, "SELECT v FROM t") == value);
                run(ro, "COMMIT"); run(w, "COMMIT");
            } else {
                run(w, "COMMIT");
                assert(scalar(ro, "SELECT v FROM t") == (captured ? value : value + 1));
                run(ro, "COMMIT");
            }
            assert(scalar(ro, "SELECT v FROM t") == ++value);
            assert(sqlite3_close(ro) == SQLITE_OK);
            ++histories;
        }
        for (unsigned finish = 0; finish < 3; ++finish) {
            ro = open_database(path, 1);
            sqlite3_stmt *read = 0, *refused = 0;
            assert(sqlite3_prepare_v2(ro, "SELECT v FROM t WHERE id=?1", -1, &read, 0) == SQLITE_OK);
            assert(sqlite3_bind_int(read, 1, 1) == SQLITE_OK);
            assert(sqlite3_step(read) == SQLITE_ROW);
            assert(sqlite3_column_int(read, 0) == value);
            assert(sqlite3_prepare_v2(ro, "UPDATE t SET v=?1", -1, &refused, 0) == SQLITE_OK);
            assert(sqlite3_bind_int(refused, 1, 99) == SQLITE_OK);
            assert(sqlite3_step(refused) == SQLITE_READONLY);
            assert(sqlite3_finalize(refused) == SQLITE_READONLY);
            assert(sqlite3_txn_state(ro, "main") == SQLITE_TXN_READ);
            run(w, "BEGIN IMMEDIATE; UPDATE t SET v=v+1");
            if (wal) run(w, "COMMIT");
            else assert(sqlite3_exec(w, "COMMIT", 0, 0, 0) == SQLITE_BUSY);
            assert(sqlite3_column_int(read, 0) == value);
            if (finish == 0) assert(sqlite3_step(read) == SQLITE_DONE);
            if (finish == 1) assert(sqlite3_reset(read) == SQLITE_OK);
            assert(sqlite3_finalize(read) == SQLITE_OK);
            assert(sqlite3_txn_state(ro, "main") == SQLITE_TXN_NONE);
            if (!wal) run(w, "COMMIT");
            assert(scalar(ro, "SELECT v FROM t") == ++value);
            assert(sqlite3_close(ro) == SQLITE_OK);
            ro = open_database(path, 1);
            assert(scalar(ro, "SELECT v FROM t") == value);
            assert(sqlite3_close(ro) == SQLITE_OK);
            ++cursors;
        }
        assert(sqlite3_close(w) == SQLITE_OK);
        sqlite3_free(path);
    }
    sqlite3 *memory = open_database(":memory:", 1);
    readonly_error(memory, "CREATE TABLE forbidden(v)");
    assert(sqlite3_close(memory) == SQLITE_OK);
    printf("PASS %u persistent write refusals, %u read-only transaction histories, %u cursor lifecycles and read-only memory creation refusal\n", rejected, histories, cursors);
}
