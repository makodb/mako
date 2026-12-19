/* Compare SQLite's connection flag and actual constraint enforcement. */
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
    if (rc) fprintf(stderr, "%s: %s\n", sql, sqlite3_errmsg(db));
    assert(rc == SQLITE_OK && s);
    return s;
}

static int enabled(sqlite3 *db) {
    sqlite3_stmt *s = prepare(db, "PRAGMA foreign_keys");
    assert(sqlite3_step(s) == SQLITE_ROW);
    int v = sqlite3_column_int(s, 0);
    assert(sqlite3_finalize(s) == SQLITE_OK);
    return v;
}

static void config(sqlite3 *db, int requested, int output) {
    int v = -1;
    int rc = sqlite3_db_config(db, SQLITE_DBCONFIG_ENABLE_FKEY, requested, output ? &v : (int *)0);
    printf("{\"config\":%d,\"out\":%d,\"pragma\":%d,\"auto\":%d}\n",
           rc, v, enabled(db), sqlite3_get_autocommit(db));
}

static void run(sqlite3 *db, const char *sql) {
    int rc = sqlite3_exec(db, sql, NULL, NULL, NULL);
    int ext = sqlite3_extended_errcode(db);
    printf("{\"rc\":%d,\"ext\":%d,\"auto\":%d,\"fk\":%d}\n",
           rc, ext, sqlite3_get_autocommit(db), enabled(db));
}

static void expiry(sqlite3 *db) {
    run(db, "PRAGMA foreign_keys=OFF");
    sqlite3_stmt *s = prepare(db, "INSERT INTO c VALUES(99)");
    config(db, 0, 1);
    printf("{\"same\":%d}\n", sqlite3_expired(s));
    config(db, 1, 1);
    printf("{\"changed\":%d}\n", sqlite3_expired(s));
    int rc = sqlite3_step(s);
    printf("{\"insert\":%d,\"reprepare\":%d}\n", rc, sqlite3_stmt_status(s, SQLITE_STMTSTATUS_REPREPARE, 0));
    sqlite3_finalize(s);
    s = prepare(db, "SELECT 1");
    sqlite3_stmt *setter = prepare(db, "PRAGMA foreign_keys=OFF");
    printf("{\"prepared\":%d,\"fk\":%d}\n", sqlite3_expired(s), enabled(db));
    assert(sqlite3_step(setter) == SQLITE_DONE);
    printf("{\"stepped\":%d}\n", sqlite3_expired(s));
    sqlite3_finalize(setter);
    sqlite3_finalize(s);
}

int main(int argc, char **argv) {
    assert(argc == 3);
    sqlite3 *db = open_db(argv[2]);
    const char *mode = argv[1];
    run(db, "CREATE TABLE p(k INTEGER PRIMARY KEY); CREATE TABLE c(k REFERENCES p(k));"
            "CREATE TABLE d(k REFERENCES p(k) DEFERRABLE INITIALLY DEFERRED)");
    if (!strcmp(mode, "expiry")) {
        expiry(db);
    } else if (!strcmp(mode, "pragma")) {
        run(db, "PRAGMA foreign_keys=ON; BEGIN");
        sqlite3_stmt *s = prepare(db, "SELECT 1");
        sqlite3_stmt *setter = prepare(db, "PRAGMA foreign_keys=OFF");
        printf("{\"prepared\":%d,\"fk\":%d}\n", sqlite3_expired(s), enabled(db));
        assert(sqlite3_step(setter) == SQLITE_DONE);
        printf("{\"stepped\":%d,\"fk\":%d}\n", sqlite3_expired(s), enabled(db));
        sqlite3_finalize(setter);
        sqlite3_finalize(s);
        run(db, "ROLLBACK");
        config(db, -1, 1);
    } else if (!strcmp(mode, "undo")) {
        config(db, 1, 1);
        run(db, "BEGIN; INSERT INTO d VALUES(12)");
        config(db, 0, 1);
        run(db, "ROLLBACK; BEGIN; COMMIT");
        config(db, 1, 1);
        run(db, "SAVEPOINT outermost; INSERT INTO d VALUES(13)");
        config(db, 0, 1);
        run(db, "RELEASE outermost");
        run(db, "ROLLBACK TO outermost; RELEASE outermost");
        config(db, 1, 1);
        run(db, "BEGIN; COMMIT");
    } else if (!strcmp(mode, "transaction")) {
        config(db, -1, 1);
        run(db, "PRAGMA foreign_keys=OFF; BEGIN; PRAGMA foreign_keys=ON");
        config(db, 1, 1);
        run(db, "INSERT INTO c VALUES(3)");
        run(db, "PRAGMA foreign_keys=OFF");
        config(db, 0, 0);
        run(db, "INSERT INTO c VALUES(3)");
        run(db, "ROLLBACK");
        config(db, 2, 1);
        sqlite3 *other = open_db(argv[2]);
        config(other, -1, 1);
        assert(sqlite3_close(other) == SQLITE_OK);
        assert(sqlite3_close(db) == SQLITE_OK);
        db = open_db(argv[2]);
        config(db, -2, 1);
    } else if (!strcmp(mode, "deferred")) {
        config(db, 1, 1);
        run(db, "BEGIN; INSERT INTO d VALUES(10)");
        run(db, "COMMIT");
        config(db, 0, 1);
        run(db, "COMMIT");
        config(db, 1, 1);
        run(db, "INSERT INTO p VALUES(10)");
        run(db, "COMMIT");
    } else {
        assert(!strcmp(mode, "rename"));
        run(db, "PRAGMA legacy_alter_table=ON; BEGIN");
        config(db, 1, 1);
        run(db, "ALTER TABLE p RENAME TO parent");
        run(db, "INSERT INTO parent VALUES(10); INSERT INTO c VALUES(10)");
        run(db, "INSERT INTO c VALUES(11)");
        run(db, "ROLLBACK");
        config(db, -1, 1);
    }
    assert(sqlite3_close(db) == SQLITE_OK);
    return 0;
}
