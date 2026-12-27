/* Exercise the same prepared mode change across peer release and retry. */
#include <sqlite3.h>
#include <assert.h>
#include <stdio.h>
#include <string.h>

static sqlite3 *connect_db(const char *path) {
    sqlite3 *db = NULL;
    assert(sqlite3_open(path, &db) == SQLITE_OK);
    assert(sqlite3_extended_result_codes(db, 1) == SQLITE_OK);
    return db;
}

static sqlite3_stmt *prepare(sqlite3 *db, const char *sql) {
    sqlite3_stmt *stmt = NULL;
    assert(sqlite3_prepare_v2(db, sql, -1, &stmt, NULL) == SQLITE_OK);
    return stmt;
}

static void execute(sqlite3 *db, const char *sql) {
    int rc = sqlite3_exec(db, sql, NULL, NULL, NULL);
    if (rc != SQLITE_OK) fprintf(stderr, "%s: %d %s\n", sql, rc, sqlite3_errmsg(db));
    assert(rc == SQLITE_OK);
}

static int calls;
static sqlite3 *blocker;
static sqlite3 *third;
static int on_busy(void *arg, int count) {
    assert(count == calls);
    ++calls;
    if (blocker) {
        if (third) {
            int rc = sqlite3_exec(third, "SELECT * FROM t", NULL, NULL, NULL);
            printf("{\"new_reader\":%d}\n", rc);
        }
        execute(blocker, "ROLLBACK");
        blocker = NULL;
        return 1;
    }
    return arg && count == 0;
}

static void attempt(sqlite3 *db, sqlite3_stmt *stmt, const char *phase) {
    calls = 0;
    int rc = sqlite3_step(stmt);
    printf("{\"phase\":\"%s\",\"step\":%d,\"aux_txn\":%d,\"twin_txn\":%d,\"busy\":%d,\"txn\":%d,"
           "\"calls\":%d,\"autocommit\":%d,\"mode\":\"%s\"}\n",
           phase, rc, sqlite3_txn_state(db, "aux"), sqlite3_txn_state(db, "twin"),
           sqlite3_stmt_busy(stmt), sqlite3_txn_state(db, "main"),
           calls, sqlite3_get_autocommit(db),
           rc == SQLITE_ROW ? (const char *)sqlite3_column_text(stmt, 0) : "");
    int end = rc == SQLITE_ROW ? sqlite3_step(stmt) : rc;
    /* Exercise direct step retry on a suspended cursor and reset elsewhere. */
    int reset = rc == SQLITE_BUSY && !strcmp(phase, "deferred-close") ? -1 : sqlite3_reset(stmt);
    printf("{\"end\":%d,\"reset\":%d,\"busy\":%d,\"txn\":%d}\n",
           end, reset, sqlite3_stmt_busy(stmt), sqlite3_txn_state(db, "main"));
}

static void report(sqlite3 *db, const char *sql) {
    sqlite3_stmt *s = prepare(db, sql);
    assert(sqlite3_step(s) == SQLITE_ROW);
    printf("{\"sql\":\"%s\",\"mode\":\"%s\"}\n", sql, sqlite3_column_text(s, 0));
    assert(sqlite3_finalize(s) == SQLITE_OK);
}

static void verify_catalog(const char *path, int expected) {
    sqlite3 *fresh = connect_db(path);
    report(fresh, "PRAGMA journal_mode");
    sqlite3_stmt *read = prepare(fresh, "SELECT v FROM t");
    assert(sqlite3_step(read) == SQLITE_ROW && sqlite3_column_int(read, 0) == expected);
    assert(sqlite3_step(read) == SQLITE_DONE);
    assert(sqlite3_finalize(read) == SQLITE_OK);
    assert(sqlite3_close(fresh) == SQLITE_OK);
}

static void attach_catalog(sqlite3 *db, const char *path, const char *sql) {
    sqlite3_stmt *s = prepare(db, sql);
    assert(sqlite3_bind_text(s, 1, path, -1, SQLITE_TRANSIENT) == SQLITE_OK);
    assert(sqlite3_step(s) == SQLITE_DONE);
    assert(sqlite3_finalize(s) == SQLITE_OK);
}

static int mixed(const char *mode, const char *main_path, const char *aux_path) {
    int main_wal = !strncmp(mode, "wal-", 4);
    int duplicate = strstr(mode, "-twin-") != NULL;
    int blocked = strstr(mode, "-block-") || strstr(mode, "-release-");
    int enter = strstr(mode, "-enter") != NULL;
    const char *sql = enter ? "PRAGMA journal_mode=WAL" : "PRAGMA journal_mode=DELETE";
    sqlite3 *db = connect_db(main_path);
    attach_catalog(db, aux_path, "ATTACH ?1 AS aux");
    execute(db, main_wal ? "PRAGMA main.journal_mode=WAL" : "PRAGMA main.journal_mode=DELETE");
    execute(db, main_wal || !strncmp(mode, "both-", 5)
                    ? "PRAGMA aux.journal_mode=DELETE" : "PRAGMA aux.journal_mode=WAL");
    execute(db, "CREATE TABLE main.t(v); INSERT INTO main.t VALUES(11);"
                "CREATE TABLE aux.t(v); INSERT INTO aux.t VALUES(22)");
    sqlite3 *peer = NULL;
    sqlite3_stmt *stmt = blocked ? prepare(db, sql) : NULL;
    if (duplicate) {
        attach_catalog(db, aux_path, "ATTACH ?1 AS twin");
        execute(db, "SELECT * FROM twin.t");
    } else if (!strstr(mode, "-free-")) {
        peer = connect_db(strstr(mode, "-aux-") ? aux_path : main_path);
        execute(peer, blocked ? "BEGIN EXCLUSIVE" : "BEGIN; SELECT * FROM t");
        if (strstr(mode, "-release-")) blocker = peer;
    }
    void *retry = strstr(mode, "-retry-") ? db : NULL;
    assert(sqlite3_busy_handler(db, on_busy, retry) == SQLITE_OK);
    if (!stmt) stmt = prepare(db, sql);
    attempt(db, stmt, "first");
    report(db, "PRAGMA main.journal_mode");
    report(db, "PRAGMA aux.journal_mode");
    if (duplicate) {
        report(db, "PRAGMA twin.journal_mode");
        execute(db, "DETACH twin");
    }
    if (peer) {
        if (!sqlite3_get_autocommit(peer)) execute(peer, "ROLLBACK");
        assert(sqlite3_close(peer) == SQLITE_OK);
    }
    attempt(db, stmt, "retry");
    assert(sqlite3_finalize(stmt) == SQLITE_OK);
    assert(sqlite3_close(db) == SQLITE_OK);
    verify_catalog(main_path, 11);
    verify_catalog(aux_path, 22);
    return 0;
}

static int attached(const char *mode, const char *main_path, const char *aux_path) {
    int wal = !strncmp(mode, "wal-", 4);
    sqlite3 *db = connect_db(main_path);
    attach_catalog(db, aux_path, "ATTACH ?1 AS aux");
    execute(db, wal ? "PRAGMA journal_mode=WAL" : "PRAGMA journal_mode=DELETE");
    execute(db, "CREATE TABLE main.t(v); INSERT INTO main.t VALUES(11);"
                "CREATE TABLE aux.t(v); INSERT INTO aux.t VALUES(22)");
    /* SQLite visits aux first. A refusal on main can leave a cached
     * aux mode that differs from the header seen through a fresh handle. */
    sqlite3 *peer = connect_db(strstr(mode, "-aux-") ? aux_path : main_path);
    execute(peer, "BEGIN; SELECT v FROM t");
    if (strstr(mode, "-release")) blocker = peer;
    if (strstr(mode, "-free")) {
        execute(peer, "ROLLBACK");
        assert(sqlite3_close(peer) == SQLITE_OK);
        peer = NULL;
    }
    assert(sqlite3_busy_handler(db, on_busy, NULL) == SQLITE_OK);
    sqlite3_stmt *stmt = prepare(db, wal ? "PRAGMA journal_mode=DELETE" : "PRAGMA journal_mode=WAL");
    attempt(db, stmt, "peer");
    report(db, "PRAGMA main.journal_mode");
    report(db, "PRAGMA aux.journal_mode");
    if (peer && !sqlite3_get_autocommit(peer)) execute(peer, "ROLLBACK");
    if (peer) assert(sqlite3_close(peer) == SQLITE_OK);
    attempt(db, stmt, "closed");
    assert(sqlite3_finalize(stmt) == SQLITE_OK);
    assert(sqlite3_close(db) == SQLITE_OK);
    verify_catalog(main_path, 11);
    verify_catalog(aux_path, 22);
    return 0;
}

int main(int argc, char **argv) {
    if (argc == 4) {
        if (strstr(argv[1], "-enter") || strstr(argv[1], "-leave"))
            return mixed(argv[1], argv[2], argv[3]);
        return attached(argv[1], argv[2], argv[3]);
    }
    assert(argc == 3);
    const char *access = strchr(argv[1], '-');
    assert(access);
    ++access;
    int wal = strncmp(argv[1], "wal-", 4) == 0;
    sqlite3 *a = connect_db(argv[2]);
    execute(a, wal ? "PRAGMA journal_mode=WAL" : "PRAGMA journal_mode=DELETE");
    execute(a, "CREATE TABLE t(v); INSERT INTO t VALUES(1),(10)");
    sqlite3 *b = connect_db(argv[2]);
    sqlite3_stmt *peer = NULL;
    if (!strcmp(access, "prepare") || !strcmp(access, "cursor")) {
        peer = prepare(b, "SELECT v FROM t");
        if (!strcmp(access, "cursor")) assert(sqlite3_step(peer) == SQLITE_ROW);
    } else if (!strcmp(access, "release") || !strcmp(access, "pending")) {
        if (!strcmp(access, "pending")) third = connect_db(argv[2]);
        execute(b, "BEGIN; SELECT v FROM t");
        blocker = b;
    } else if (!strcmp(access, "writer")) {
        execute(b, "BEGIN IMMEDIATE; INSERT INTO t VALUES(100)");
    } else if (!strcmp(access, "transaction") || !strcmp(access, "retry")) {
        execute(b, "BEGIN; SELECT v FROM t");
    } else if (!strcmp(access, "table")) {
        execute(b, "SELECT v FROM t");
    } else if (!strcmp(access, "literal")) {
        execute(b, "SELECT 1");
    } else if (!strcmp(access, "pragma")) {
        execute(b, "PRAGMA journal_mode");
    } else {
        assert(!strcmp(access, "open"));
    }

    sqlite3_stmt *change = prepare(a, wal ? "PRAGMA journal_mode=DELETE"
                                          : "PRAGMA journal_mode=WAL");
    void *retry = !strcmp(access, "retry") ? a : NULL;
    assert(sqlite3_busy_handler(a, on_busy, retry) == SQLITE_OK);
    attempt(a, change, "peer");
    if (peer) {
        assert(sqlite3_close_v2(b) == SQLITE_OK);
        attempt(a, change, "deferred-close");
        assert(sqlite3_finalize(peer) == SQLITE_OK);
    } else {
        if (!sqlite3_get_autocommit(b)) execute(b, "ROLLBACK");
        assert(sqlite3_close(b) == SQLITE_OK);
    }
    attempt(a, change, "closed");
    assert(sqlite3_finalize(change) == SQLITE_OK);
    sqlite3 *fresh = connect_db(argv[2]);
    sqlite3_stmt *mode = prepare(fresh, "PRAGMA journal_mode");
    assert(sqlite3_step(mode) == SQLITE_ROW);
    printf("{\"fresh\":\"%s\"}\n", sqlite3_column_text(mode, 0));
    assert(sqlite3_finalize(mode) == SQLITE_OK);
    sqlite3_stmt *sum = prepare(fresh, "SELECT sum(v) FROM t");
    assert(sqlite3_step(sum) == SQLITE_ROW && sqlite3_column_int(sum, 0) == 11);
    assert(sqlite3_finalize(sum) == SQLITE_OK);
    assert(sqlite3_close(fresh) == SQLITE_OK);
    if (third) assert(sqlite3_close(third) == SQLITE_OK);
    assert(sqlite3_close(a) == SQLITE_OK);
    return 0;
}
