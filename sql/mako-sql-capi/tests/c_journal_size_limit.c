/* Compare preparation-time settings and catalog lifetimes using SQLite's C API. */
#include <sqlite3.h>
#include <assert.h>
#include <stdio.h>
#include <string.h>

static sqlite3 *open_db(const char *path) {
    sqlite3 *db = NULL;
    assert(sqlite3_open(path, &db) == SQLITE_OK);
    return db;
}
static sqlite3_stmt *prepare(sqlite3 *db, const char *sql) {
    sqlite3_stmt *s = NULL;
    int rc = sqlite3_prepare_v2(db, sql, -1, &s, NULL);
    if (rc != SQLITE_OK) fprintf(stderr, "%s: %s\n", sql, sqlite3_errmsg(db));
    assert(rc == SQLITE_OK && s);
    return s;
}
static void execute(sqlite3 *db, const char *sql) {
    assert(sqlite3_exec(db, sql, NULL, NULL, NULL) == SQLITE_OK);
}
static void attach(sqlite3 *db, const char *path) {
    sqlite3_stmt *s = prepare(db, "ATTACH ? AS aux");
    assert(sqlite3_bind_text(s, 1, path, -1, SQLITE_TRANSIENT) == SQLITE_OK);
    assert(sqlite3_step(s) == SQLITE_DONE);
    assert(sqlite3_finalize(s) == SQLITE_OK);
}
static void inspect(sqlite3 *db, sqlite3_stmt *s) {
    assert(sqlite3_column_count(s) == 1);
    assert(strcmp(sqlite3_column_name(s, 0), "journal_size_limit") == 0);
    assert(sqlite3_step(s) == SQLITE_ROW);
    assert(sqlite3_column_type(s, 0) == SQLITE_INTEGER);
    printf("{\"value\":%lld,\"main\":%d,\"aux\":%d,\"autocommit\":%d}\n",
           (long long)sqlite3_column_int64(s, 0), sqlite3_txn_state(db, "main"),
           sqlite3_txn_state(db, "aux"), sqlite3_get_autocommit(db));
    assert(sqlite3_step(s) == SQLITE_DONE);
}
static void check(sqlite3 *db, const char *sql) {
    sqlite3_stmt *s = prepare(db, sql);
    inspect(db, s);
    assert(sqlite3_finalize(s) == SQLITE_OK);
}
int main(int argc, char **argv) {
    assert(argc == 4);
    sqlite3 *db = open_db(argv[2]);
    if (!strcmp(argv[1], "tokens")) {
        const char *values[] = {"0", "1", "-99", "2147483648", "9223372036854775807",
            "9223372036854775808", "-9223372036854775809", "0x10", "+0x10", "-0x10",
            "0xFFFFFFFFFFFFFFFF", "0x10000000000000003", "12.9", "8e12", "ON", "off",
            "'19xyz'", "'0x123g'", "'  315 '", "'+019'", "''", "false", "DEFAULT"};
        for (unsigned i = 0; i < sizeof(values)/sizeof(*values); ++i) {
            char sql[128];
            snprintf(sql, sizeof(sql), "PRAGMA journal_size_limit=%s", values[i]);
            check(db, sql);
        }
    } else if (!strcmp(argv[1], "prepare")) {
        check(db, "PRAGMA journal_size_limit");
        sqlite3_stmt *set = prepare(db, "PRAGMA journal_size_limit(123)");
        check(db, "PRAGMA main.journal_size_limit");
        sqlite3_stmt *get = prepare(db, "PRAGMA journal_size_limit");
        check(db, "PRAGMA journal_size_limit=999");
        inspect(db, get);
        inspect(db, set);
        check(db, "PRAGMA journal_size_limit");
        assert(sqlite3_reset(set) == SQLITE_OK);
        inspect(db, set);
        check(db, "PRAGMA journal_size_limit");
        assert(sqlite3_finalize(set) == SQLITE_OK);
        assert(sqlite3_finalize(get) == SQLITE_OK);
        sqlite3 *peer = open_db(argv[2]);
        check(peer, "PRAGMA journal_size_limit");
        assert(sqlite3_close(peer) == SQLITE_OK);
    } else if (!strcmp(argv[1], "aliases")) {
        attach(db, argv[3]);
        check(db, "PRAGMA journal_size_limit=100");
        check(db, "PRAGMA aux.journal_size_limit");
        check(db, "PRAGMA aux.journal_size_limit=200");
        check(db, "PRAGMA temp.journal_size_limit=300");
        execute(db, "BEGIN");
        check(db, "PRAGMA aux.journal_size_limit=400");
        execute(db, "ROLLBACK");
        check(db, "PRAGMA aux.journal_size_limit");
        check(db, "PRAGMA main.journal_size_limit");
        check(db, "PRAGMA temp.journal_size_limit");
        execute(db, "DETACH aux");
        attach(db, argv[3]);
        check(db, "PRAGMA aux.journal_size_limit");
        execute(db, "PRAGMA temp_store=MEMORY");
        check(db, "PRAGMA temp.journal_size_limit");
    } else if (!strcmp(argv[1], "exclusive")) {
        execute(db, "PRAGMA journal_mode=DELETE; CREATE TABLE t(v)");
        sqlite3 *peer = open_db(argv[2]);
        execute(db, "BEGIN EXCLUSIVE");
        check(peer, "PRAGMA journal_size_limit=91");
        check(peer, "PRAGMA journal_size_limit");
        check(db, "PRAGMA journal_size_limit");
        execute(db, "ROLLBACK");
        check(peer, "PRAGMA journal_size_limit");
        assert(sqlite3_close(peer) == SQLITE_OK);
    } else if (!strcmp(argv[1], "lifetime")) {
        check(db, "PRAGMA journal_size_limit=50000");
        execute(db, "PRAGMA journal_mode=DELETE; CREATE TABLE t(v); INSERT INTO t VALUES(1)");
        check(db, "PRAGMA journal_size_limit");
        execute(db, "BEGIN; UPDATE t SET v=2; SAVEPOINT s");
        check(db, "PRAGMA journal_size_limit=80000");
        execute(db, "ROLLBACK TO s; RELEASE s; COMMIT");
        check(db, "PRAGMA journal_size_limit");
        execute(db, "PRAGMA journal_mode=WAL; PRAGMA query_only=ON");
        check(db, "PRAGMA journal_size_limit");
        check(db, "PRAGMA journal_size_limit=101");
        assert(sqlite3_close(db) == SQLITE_OK);
        db = open_db(argv[2]);
        check(db, "PRAGMA journal_size_limit");
        sqlite3_stmt *s = prepare(db, "SELECT v FROM t");
        assert(sqlite3_step(s) == SQLITE_ROW && sqlite3_column_int(s, 0) == 2);
        assert(sqlite3_step(s) == SQLITE_DONE);
        assert(sqlite3_finalize(s) == SQLITE_OK);
    } else {
        assert(!strcmp(argv[1], "table"));
        attach(db, argv[3]);
        execute(db, "PRAGMA journal_size_limit=31; PRAGMA aux.journal_size_limit=49");
        check(db, "SELECT * FROM pragma_journal_size_limit");
        check(db, "SELECT * FROM pragma_journal_size_limit('aux')");
        check(db, "SELECT * FROM pragma_journal_size_limit('temp')");
        check(db, "SELECT * FROM main.pragma_journal_size_limit");
        check(db, "SELECT * FROM temp.pragma_journal_size_limit");
        check(db, "SELECT * FROM aux.pragma_journal_size_limit");
        check(db, "SELECT * FROM aux.pragma_journal_size_limit('aux')");
        check(db, "SELECT journal_size_limit FROM pragma_journal_size_limit WHERE schema='aux'");
        check(db, "SELECT schema IS NULL AS journal_size_limit FROM pragma_journal_size_limit('aux')");
        execute(db, "PRAGMA aux.journal_size_limit=50");
        check(db, "SELECT * FROM pragma_journal_size_limit('aux')");
        check(db, "SELECT synchronous AS journal_size_limit FROM pragma_synchronous('temp')");
        check(db, "SELECT synchronous AS journal_size_limit FROM aux.pragma_synchronous('aux')");
    }
    assert(sqlite3_close(db) == SQLITE_OK);
    return 0;
}
