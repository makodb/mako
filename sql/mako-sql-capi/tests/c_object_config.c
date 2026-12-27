/* Compare SQL effects and statement lifetimes with the same SQLite C fixture. */
#include <sqlite3.h>
#include <assert.h>
#include <stdio.h>
#include <string.h>

#define TRIGGER SQLITE_DBCONFIG_ENABLE_TRIGGER
#define VIEW SQLITE_DBCONFIG_ENABLE_VIEW

static sqlite3 *open_db(const char *path) {
    sqlite3 *db = NULL;
    assert(sqlite3_open(path, &db) == SQLITE_OK);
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

static void config(sqlite3 *db, int op, int value, int output) {
    int result = -1;
    int rc = sqlite3_db_config(db, op, value, output ? &result : (int *)0);
    printf("{\"config\":%d,\"value\":%d}\n", rc, result);
}

/* All result columns are integers. Keep prepare errors separate from step errors. */
static void run(sqlite3 *db, const char *sql) {
    sqlite3_stmt *s = NULL;
    int rc = sqlite3_prepare_v2(db, sql, -1, &s, NULL);
    printf("{\"prepare\":%d,\"rows\":[", rc);
    if (rc == SQLITE_OK) {
        int row = 0;
        while ((rc = sqlite3_step(s)) == SQLITE_ROW) {
            printf("%s[", row++ ? "," : "");
            for (int i = 0; i < sqlite3_column_count(s); ++i) {
                if (i) putchar(',');
                if (sqlite3_column_type(s, i) == SQLITE_NULL) printf("null");
                else printf("%lld", (long long)sqlite3_column_int64(s, i));
            }
            putchar(']');
        }
    }
    printf("],\"rc\":%d,\"auto\":%d}\n", rc, sqlite3_get_autocommit(db));
    sqlite3_finalize(s);
}

static void lifetime(sqlite3 *db, const char *path, int op) {
    config(db, op, -1, 1);
    sqlite3_stmt *s = prepare(db, op == VIEW ? "SELECT k FROM v" : "INSERT INTO t VALUES(2)");
    config(db, op, 2, 1);
    printf("{\"unchanged\":%d}\n", sqlite3_expired(s));
    config(db, op, 0, 0);
    printf("{\"changed\":%d}\n", sqlite3_expired(s));
    int rc = sqlite3_step(s);
    printf("{\"step\":%d,\"reprepare\":%d}\n", rc, sqlite3_stmt_status(s, SQLITE_STMTSTATUS_REPREPARE, 0));
    sqlite3_finalize(s);
    setup(db, "BEGIN; ROLLBACK");
    config(db, op, -2, 1);
    config(db, op == VIEW ? TRIGGER : VIEW, -1, 1);
    run(db, "SELECT k FROM v ORDER BY k");
    run(db, "SELECT k FROM log ORDER BY k");
    sqlite3 *other = open_db(path);
    config(other, op, -1, 1);
    run(other, "INSERT INTO t VALUES(3)");
    run(other, "SELECT k FROM v ORDER BY k");
    assert(sqlite3_close(other) == SQLITE_OK);
    config(db, op, 1, 1);
    run(db, "INSERT INTO t VALUES(4)");
    run(db, "SELECT k FROM log ORDER BY k");
}

static void views(sqlite3 *db) {
    setup(db, "CREATE TEMP VIEW local AS SELECT k FROM t;"
              "CREATE TEMP VIEW nested AS SELECT k FROM main.v;"
              "CREATE TABLE src(k); CREATE TRIGGER consume AFTER INSERT ON src BEGIN "
              "INSERT INTO log SELECT k FROM v; END");
    config(db, VIEW, 0, 1);
    run(db, "SELECT k FROM v");
    run(db, "SELECT k FROM local");
    run(db, "SELECT k FROM nested");
    run(db, "SELECT (SELECT k FROM v)");
    run(db, "WITH v(k) AS (VALUES(8)) SELECT k FROM v");
    run(db, "SELECT count(*) FROM pragma_table_info('v')");
    run(db, "INSERT INTO src VALUES(3)");
    run(db, "SELECT count(*) FROM src");
    run(db, "CREATE VIEW later AS SELECT k FROM v");
    run(db, "SELECT k FROM later");
    config(db, VIEW, 1, 1);
    run(db, "SELECT k FROM later");
    run(db, "INSERT INTO src VALUES(4)");
    run(db, "SELECT k FROM log ORDER BY k");
}

static void writes(sqlite3 *db, int op) {
    setup(db, "CREATE TRIGGER vi INSTEAD OF INSERT ON v BEGIN INSERT INTO log VALUES(new.k); END;"
              "CREATE TRIGGER vu INSTEAD OF UPDATE ON v BEGIN INSERT INTO log VALUES(new.k+10); END;"
              "CREATE TRIGGER vd INSTEAD OF DELETE ON v BEGIN INSERT INTO log VALUES(old.k+20); END");
    config(db, op, 0, 1);
    for (int i = 0; i < 2; ++i) {
        run(db, "INSERT INTO v VALUES(2)");
        run(db, "UPDATE v SET k=4");
        run(db, "DELETE FROM v");
        run(db, "SELECT k FROM log ORDER BY k");
        if (!i) config(db, op, 1, 1);
    }
}

static void triggers(sqlite3 *db) {
    setup(db, "CREATE TEMP TABLE tmp(k);"
              "CREATE TEMP TRIGGER own AFTER INSERT ON tmp BEGIN INSERT INTO log VALUES(new.k+10); END;"
              "CREATE TEMP TRIGGER crossdb AFTER INSERT ON main.t BEGIN INSERT INTO log VALUES(new.k+20); END");
    config(db, TRIGGER, 0, 1);
    run(db, "INSERT INTO t VALUES(2) RETURNING k");
    run(db, "INSERT INTO tmp VALUES(3)");
    run(db, "SELECT k FROM log ORDER BY k");
    run(db, "CREATE TRIGGER extra AFTER INSERT ON t BEGIN INSERT INTO log VALUES(new.k+30); END");
    run(db, "INSERT INTO t VALUES(4)");
    run(db, "SELECT k FROM log ORDER BY k");
    config(db, TRIGGER, 1, 1);
    run(db, "INSERT INTO t VALUES(5)");
    run(db, "INSERT INTO tmp VALUES(6)");
    run(db, "SELECT k FROM log ORDER BY k");
}

static void cascade(sqlite3 *db) {
    setup(db, "PRAGMA foreign_keys=ON; CREATE TABLE p(id INTEGER PRIMARY KEY);"
              "CREATE TABLE c(pid REFERENCES p(id) ON UPDATE CASCADE ON DELETE CASCADE);"
              "CREATE TRIGGER child AFTER DELETE ON c BEGIN INSERT INTO log VALUES(old.pid); END;"
              "INSERT INTO p VALUES(10),(20); INSERT INTO c VALUES(10),(20); BEGIN");
    config(db, TRIGGER, 0, 1);
    run(db, "UPDATE p SET id=11 WHERE id=10");
    run(db, "SELECT pid FROM c ORDER BY pid");
    run(db, "DELETE FROM p WHERE id=11");
    run(db, "SELECT pid FROM c ORDER BY pid");
    run(db, "SELECT k FROM log ORDER BY k");
    config(db, TRIGGER, 1, 1);
    run(db, "DELETE FROM p WHERE id=20");
    run(db, "SELECT k FROM log ORDER BY k");
    run(db, "ROLLBACK");
    run(db, "SELECT pid FROM c ORDER BY pid");
}

static void attached(sqlite3 *db, const char *path) {
    sqlite3_stmt *s = prepare(db, "ATTACH ? AS aux");
    assert(sqlite3_bind_text(s, 1, path, -1, SQLITE_STATIC) == SQLITE_OK);
    assert(sqlite3_step(s) == SQLITE_DONE);
    assert(sqlite3_finalize(s) == SQLITE_OK);
    setup(db, "CREATE TABLE aux.t(k); CREATE TABLE aux.log(k);"
              "CREATE VIEW aux.v AS SELECT k FROM t;"
              "CREATE TRIGGER aux.tr AFTER INSERT ON t BEGIN INSERT INTO log VALUES(new.k); END;"
              "CREATE TEMP TRIGGER other AFTER INSERT ON aux.t BEGIN INSERT INTO log VALUES(new.k+10); END");
    config(db, VIEW, 0, 1);
    config(db, TRIGGER, 0, 1);
    run(db, "INSERT INTO aux.t VALUES(5)");
    run(db, "SELECT k FROM aux.v");
    run(db, "SELECT k FROM aux.log");
    run(db, "SELECT k FROM main.log");
    config(db, VIEW, 1, 1);
    config(db, TRIGGER, 1, 1);
    run(db, "INSERT INTO aux.t VALUES(6)");
    run(db, "SELECT k FROM aux.v ORDER BY k");
    run(db, "SELECT k FROM aux.log ORDER BY k");
    run(db, "SELECT k FROM main.log ORDER BY k");
}

static void temp_views(sqlite3 *db) {
    setup(db, "CREATE TEMP VIEW vt AS SELECT k FROM t;"
              "CREATE TEMP TRIGGER tmp_write INSTEAD OF INSERT ON vt BEGIN INSERT INTO log VALUES(new.k); END;"
              "CREATE TEMP TRIGGER main_write INSTEAD OF INSERT ON main.v BEGIN INSERT INTO log VALUES(new.k+100); END");
    config(db, TRIGGER, 0, 1);
    config(db, VIEW, 0, 1);
    run(db, "INSERT INTO vt VALUES(2)");
    run(db, "INSERT INTO v VALUES(3)");
    run(db, "SELECT k FROM log ORDER BY k");
    run(db, "SELECT k FROM vt");
    config(db, TRIGGER, 1, 1);
    run(db, "INSERT INTO vt VALUES(4)");
    run(db, "INSERT INTO v VALUES(5)");
    run(db, "SELECT k FROM log ORDER BY k");
}

static void expansion(sqlite3 *db) {
    setup(db, "CREATE TABLE src(k); CREATE INDEX ti ON t(k);"
              "CREATE TRIGGER indirect AFTER INSERT ON src WHEN EXISTS (SELECT 1 FROM v) "
              "BEGIN INSERT INTO log VALUES(new.k); END");
    config(db, VIEW, 0, 1);
    run(db, "SELECT 1 IN v");
    run(db, "SELECT count(*) FROM t WHERE k IN (SELECT k FROM v)");
    run(db, "SELECT * FROM v LIMIT 0");
    run(db, "CREATE TABLE copy AS SELECT * FROM v");
    run(db, "INSERT INTO t SELECT k FROM v");
    run(db, "INSERT INTO src VALUES(5)");
    run(db, "SELECT count(*) FROM src");
    config(db, TRIGGER, 0, 1);
    run(db, "INSERT INTO src VALUES(6)");
    run(db, "SELECT k FROM src ORDER BY k");
    run(db, "SELECT k FROM log ORDER BY k");
    run(db, "DROP VIEW v");
    run(db, "CREATE VIEW v AS SELECT k FROM t");
    run(db, "SELECT count(*) FROM v");
}

static void returning(sqlite3 *db) {
    setup(db, "CREATE TRIGGER vi INSTEAD OF INSERT ON v BEGIN INSERT INTO log VALUES(new.k); END");
    config(db, VIEW, 0, 1);
    run(db, "INSERT INTO v VALUES(9) RETURNING k");
    run(db, "INSERT INTO v VALUES(10) RETURNING *");
    run(db, "INSERT INTO v VALUES(11) RETURNING (SELECT count(*) FROM v)");
    run(db, "INSERT INTO v SELECT k FROM t RETURNING k");
    run(db, "SELECT k FROM log ORDER BY k");
    config(db, VIEW, 1, 1);
    run(db, "INSERT INTO v VALUES(12) RETURNING k");
    run(db, "SELECT k FROM log ORDER BY k");
}

static void active(sqlite3 *db) {
    setup(db, "INSERT INTO t VALUES(2),(3)");
    sqlite3_stmt *s = prepare(db, "SELECT k FROM v ORDER BY k");
    assert(sqlite3_step(s) == SQLITE_ROW);
    config(db, VIEW, 0, 1);
    printf("{\"first\":%d}\n", sqlite3_column_int(s, 0));
    int rc = sqlite3_step(s);
    printf("{\"next\":%d,\"second\":%d}\n", rc, sqlite3_column_int(s, 0));
    printf("{\"reset\":%d}\n", sqlite3_reset(s));
    printf("{\"denied\":%d}\n", sqlite3_step(s));
    sqlite3_reset(s);
    config(db, VIEW, 1, 1);
    rc = sqlite3_step(s);
    printf("{\"restored\":%d,\"first\":%d}\n", rc, sqlite3_column_int(s, 0));
    sqlite3_finalize(s);
}

int main(int argc, char **argv) {
    assert(argc == 4);
    sqlite3 *db = open_db(argv[2]);
    const char *mode = argv[1];
    setup(db, "CREATE TABLE t(k INTEGER); INSERT INTO t VALUES(1);"
              "CREATE TABLE log(k); CREATE VIEW v AS SELECT k FROM t;"
              "CREATE TRIGGER tr AFTER INSERT ON t BEGIN INSERT INTO log VALUES(new.k); END");
    if (!strcmp(mode, "trigger")) lifetime(db, argv[2], TRIGGER);
    else if (!strcmp(mode, "view")) lifetime(db, argv[2], VIEW);
    else if (!strcmp(mode, "views")) views(db);
    else if (!strcmp(mode, "write-view")) writes(db, VIEW);
    else if (!strcmp(mode, "write-trigger")) writes(db, TRIGGER);
    else if (!strcmp(mode, "triggers")) triggers(db);
    else if (!strcmp(mode, "cascade")) cascade(db);
    else if (!strcmp(mode, "attached")) attached(db, argv[3]);
    else if (!strcmp(mode, "temp-views")) temp_views(db);
    else if (!strcmp(mode, "expansion")) expansion(db);
    else if (!strcmp(mode, "active")) active(db);
    else if (!strcmp(mode, "returning")) returning(db);
    else assert(0);
    assert(sqlite3_close(db) == SQLITE_OK);
    return 0;
}
