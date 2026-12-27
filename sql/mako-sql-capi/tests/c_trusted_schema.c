/* Count function calls as well as rows, errors and statement expiry. */
#include "sqlite3.h"
#include <assert.h>
#include <stdio.h>
#include <string.h>

static int calls;
static void scalar(sqlite3_context *ctx, int argc, sqlite3_value **argv) {
    assert(argc == 1);
    calls++;
    sqlite3_result_int(ctx, sqlite3_value_int(argv[0]) + 10);
}

static sqlite3 *open_db(const char *path, int flags) {
    sqlite3 *db = NULL;
    assert(sqlite3_open(path, &db) == SQLITE_OK);
    assert(sqlite3_create_function_v2(db, "app", 1, SQLITE_UTF8 | SQLITE_DETERMINISTIC | flags,
        NULL, scalar, NULL, NULL, NULL) == SQLITE_OK);
    return db;
}

static void setup(sqlite3 *db, const char *sql) {
    int rc = sqlite3_exec(db, sql, NULL, NULL, NULL);
    if (rc) fprintf(stderr, "%s: %s\n", sql, sqlite3_errmsg(db));
    assert(rc == SQLITE_OK);
}

static sqlite3_stmt *prepare(sqlite3 *db, const char *sql) {
    sqlite3_stmt *s = NULL;
    assert(sqlite3_prepare_v2(db, sql, -1, &s, NULL) == SQLITE_OK && s);
    return s;
}

static void config(sqlite3 *db, int value, int output) {
    int result = -1;
    int rc = sqlite3_db_config(db, SQLITE_DBCONFIG_TRUSTED_SCHEMA, value, output ? &result : (int *)0);
    sqlite3_stmt *s = prepare(db, "PRAGMA trusted_schema");
    assert(sqlite3_step(s) == SQLITE_ROW);
    printf("{\"config\":%d,\"out\":%d,\"trusted\":%d}\n", rc, result, sqlite3_column_int(s, 0));
    sqlite3_finalize(s);
}

static void run(sqlite3 *db, const char *sql) {
    sqlite3_stmt *s = NULL;
    int before = calls;
    int code = sqlite3_prepare_v2(db, sql, -1, &s, NULL);
    int rc = code;
    printf("{\"prepare\":%d,\"rows\":[", code);
    if (code == SQLITE_OK) {
        int row = 0;
        while ((rc = sqlite3_step(s)) == SQLITE_ROW) {
            assert(sqlite3_column_count(s) == 1);
            printf("%s%d", row++ ? "," : "", sqlite3_column_int(s, 0));
        }
    }
    printf("],\"rc\":%d,\"calls\":%d,\"auto\":%d}\n",
           rc, calls-before, sqlite3_get_autocommit(db));
    sqlite3_finalize(s);
}

static void objects(sqlite3 *db, const char *mode) {
    setup(db, "CREATE TABLE t(x); CREATE TABLE log(x);"
              "CREATE VIEW v AS SELECT app(1) AS x;"
              "CREATE TEMP VIEW tv AS SELECT app(2) AS x;"
              "CREATE TRIGGER tr AFTER INSERT ON t BEGIN INSERT INTO log VALUES(app(new.x)); END;"
              "CREATE TEMP TABLE tt(x);"
              "CREATE TEMP TRIGGER tmp AFTER INSERT ON tt BEGIN INSERT INTO log VALUES(app(new.x)); END");
    for (int i = 0; i < 2; ++i) {
        if (!strcmp(mode, "pragma")) {
            setup(db, i ? "PRAGMA trusted_schema=ON" : "PRAGMA trusted_schema=OFF");
            config(db, -1, 1);
        } else {
            config(db, i, 1);
        }
        run(db, "SELECT app(0)");
        run(db, "SELECT x FROM v");
        run(db, "SELECT x FROM tv");
        run(db, "INSERT INTO t VALUES(3)");
        run(db, "INSERT INTO tt VALUES(4)");
        run(db, "SELECT x FROM log ORDER BY x");
    }
}

static void expiry(sqlite3 *db) {
    setup(db, "CREATE VIEW v AS SELECT app(5) AS x");
    sqlite3_stmt *s = prepare(db, "SELECT x FROM v");
    config(db, 2, 1);
    printf("{\"same\":%d}\n", sqlite3_expired(s));
    config(db, 0, 0);
    printf("{\"changed\":%d}\n", sqlite3_expired(s));
    int rc = sqlite3_step(s);
    printf("{\"step\":%d,\"calls\":%d}\n", rc, calls);
    sqlite3_finalize(s);
    s = prepare(db, "SELECT 1");
    sqlite3_stmt *setter = prepare(db, "PRAGMA trusted_schema=ON");
    config(db, -2, 1);
    printf("{\"prepared\":%d}\n", sqlite3_expired(s));
    assert(sqlite3_step(setter) == SQLITE_DONE);
    printf("{\"stepped\":%d}\n", sqlite3_expired(s));
    sqlite3_finalize(setter);
    sqlite3_finalize(s);
    run(db, "SELECT x FROM v");
}

static void lifetime(sqlite3 *db, const char *path) {
    setup(db, "CREATE VIEW v AS SELECT app(8) AS x; BEGIN");
    config(db, 0, 1);
    run(db, "SELECT x FROM v");
    run(db, "ROLLBACK");
    config(db, -1, 1);
    sqlite3 *other = open_db(path, 0);
    config(other, -1, 1);
    run(other, "SELECT x FROM v");
    assert(sqlite3_close(other) == SQLITE_OK);
    run(db, "SELECT x FROM v");
    config(db, 1, 1);
    run(db, "SELECT x FROM v");
}

int main(int argc, char **argv) {
    assert(argc == 3);
    const char *mode = argv[1];
    int flags = !strcmp(mode, "direct") ? SQLITE_DIRECTONLY :
                !strcmp(mode, "innocuous") ? SQLITE_INNOCUOUS : 0;
    sqlite3 *db = open_db(argv[2], flags);
    if (!strcmp(mode, "expiry")) expiry(db);
    else if (!strcmp(mode, "lifetime")) lifetime(db, argv[2]);
    else objects(db, mode);
    assert(sqlite3_close(db) == SQLITE_OK);
    return 0;
}
