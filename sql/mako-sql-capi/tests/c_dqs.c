/* Compare name resolution and statement expiry under each DQS setting. */
#include "sqlite3.h"
#include <assert.h>
#include <stdio.h>
#include <string.h>

static sqlite3 *open_db(const char *path) {
    sqlite3 *db = NULL;
    assert(sqlite3_open(path, &db) == SQLITE_OK);
    return db;
}

static void config(sqlite3 *db, int option, int value, int output) {
    int result = -1;
    int rc = sqlite3_db_config(db, option, value, output ? &result : (int *)0);
    printf("{\"rc\":%d,\"out\":%d}\n", rc, result);
}

static void run(sqlite3 *db, const char *sql) {
    sqlite3_stmt *s = NULL;
    int rc = sqlite3_prepare_v2(db, sql, -1, &s, NULL);
    printf("{\"prepare\":%d,\"rows\":[", rc);
    if (rc == SQLITE_OK) {
        int row = 0;
        while ((rc = sqlite3_step(s)) == SQLITE_ROW) {
            assert(sqlite3_column_count(s) == 1);
            printf("%s%d", row++ ? "," : "", sqlite3_column_int(s, 0));
        }
    }
    printf("],\"rc\":%d}\n", rc);
    sqlite3_finalize(s);
}

static void matrix(sqlite3 *db, int dml, int ddl) {
    config(db, SQLITE_DBCONFIG_DQS_DML, dml, 1);
    config(db, SQLITE_DBCONFIG_DQS_DDL, ddl, 1);
    run(db, "CREATE TABLE t(x)");
    run(db, "INSERT INTO t VALUES(7)");
    run(db, "SELECT \"x\" FROM t");
    run(db, "SELECT \"42\" FROM t");
    run(db, "SELECT t.\"42\" FROM t");
    run(db, "SELECT '42' FROM t");
    run(db, "INSERT INTO t VALUES(\"23\")");
    run(db, "UPDATE t SET x=\"11\" WHERE x=7");
    run(db, "SELECT x FROM t ORDER BY rowid");
    run(db, "DELETE FROM t WHERE x=\"11\"");
    run(db, "SELECT count(*) FROM t");
    run(db, "CREATE TABLE c(x CHECK(x<>\"no\"))");
    run(db, "INSERT INTO c VALUES('no')");
    run(db, "CREATE TABLE g(x,y AS (x + \"3\"))");
    run(db, "INSERT INTO g VALUES(5)");
    run(db, "SELECT y FROM g");
    run(db, "CREATE INDEX i ON t(x + \"4\")");
    run(db, "CREATE INDEX p ON t(x) WHERE x <> \"5\"");
    run(db, "CREATE TABLE a AS SELECT \"13\" AS b");
    run(db, "SELECT b FROM a");
    run(db, "CREATE VIEW v AS SELECT \"14\" AS b");
    run(db, "SELECT b FROM v");
    run(db, "CREATE TABLE d(x DEFAULT \"12\")");
    run(db, "INSERT INTO d DEFAULT VALUES");
    run(db, "SELECT x FROM d");
    run(db, "CREATE INDEX literal ON t(\"missing\")");
    run(db, "CREATE TEMP TABLE u(x, CHECK(x<>\"no\"))");
    run(db, "INSERT INTO u VALUES('no')");
    run(db, "CREATE TABLE audit(x)");
    run(db, "CREATE TRIGGER tr AFTER INSERT ON t BEGIN INSERT INTO audit VALUES(\"41\"); END");
    run(db, "INSERT INTO t VALUES(33)");
    run(db, "SELECT x FROM audit");
}

static void nested_values(sqlite3 *db, int dml, int ddl) {
    config(db, SQLITE_DBCONFIG_DQS_DML, dml, 1);
    config(db, SQLITE_DBCONFIG_DQS_DDL, ddl, 1);
    run(db, "CREATE TABLE t(x)");
    run(db, "CREATE TABLE log(v)");
    run(db, "INSERT INTO t VALUES(lower(\"ABC\"))");
    run(db, "INSERT INTO t VALUES('pre'||\"x\")");
    run(db, "INSERT INTO t VALUES(upper(\"a\"\"b\"))");
    run(db, "INSERT INTO t VALUES(lower(t.\"x\"))");
    run(db, "INSERT INTO t VALUES(lower(x))");
    run(db, "INSERT INTO t VALUES(lower([absent]))");
    run(db, "INSERT INTO t VALUES(lower('OK'))");
    run(db, "SELECT x IN ('abc','prex','A\"B','ok') FROM t ORDER BY rowid");
    run(db, "CREATE TRIGGER tr AFTER INSERT ON t BEGIN INSERT INTO log VALUES(new.x||\"tag\"); END");
    run(db, "SAVEPOINT s");
    run(db, "INSERT INTO t VALUES('first')");
    run(db, "SELECT v='firsttag' FROM log");
    run(db, "ROLLBACK TO s");
    run(db, "RELEASE s");
    config(db, SQLITE_DBCONFIG_DQS_DML, !dml, 1);
    run(db, "INSERT INTO t VALUES('next')");
    run(db, "SELECT v='nexttag' FROM log");
    run(db, "SELECT count(*) FROM t");
}

static void stored(const char *path, sqlite3 *db) {
    run(db, "CREATE TABLE t(x CHECK(x<>\"no\"), y AS (x+\"4\") STORED)");
    run(db, "CREATE INDEX i ON t(x+\"2\")");
    run(db, "CREATE INDEX p ON t(x) WHERE x<>\"no\"");
    run(db, "INSERT INTO t VALUES(3)");
    run(db, "SELECT y FROM t");
    run(db, "SELECT count(*) FROM sqlite_schema WHERE instr(sql,'\"')>0");
    assert(sqlite3_close(db) == SQLITE_OK);
    db = open_db(path);
    config(db, SQLITE_DBCONFIG_DQS_DML, 0, 1);
    config(db, SQLITE_DBCONFIG_DQS_DDL, 0, 1);
    run(db, "INSERT INTO t VALUES('no')");
    run(db, "INSERT INTO t VALUES(5)");
    run(db, "SELECT y FROM t ORDER BY rowid");
    run(db, "SELECT x FROM t INDEXED BY i WHERE x+'2'=7");
    run(db, "SELECT x FROM t INDEXED BY p WHERE x<>'no' ORDER BY x");
    run(db, "SELECT \"y\" FROM t WHERE x=3");
    run(db, "SELECT \"absent\" FROM t");
    run(db, "REINDEX i");
    run(db, "SELECT count(*) FROM sqlite_schema WHERE instr(sql,'\"')>0");
    assert(sqlite3_close(db) == SQLITE_OK);
}

static void names(sqlite3 *db) {
    run(db, "CREATE TABLE t(x, y AS (\"z\"+\"5\"), z, CHECK(\"z\"<>\"x\"))");
    run(db, "INSERT INTO t VALUES(1,1)");
    run(db, "INSERT INTO t VALUES(2,3)");
    run(db, "SELECT y FROM t");
    run(db, "SELECT \"rowid\" FROM t");
    run(db, "CREATE INDEX i ON t(\"missing\")");
    run(db, "CREATE INDEX j ON t('missing')");
    run(db, "CREATE TABLE a(x CHECK(bad))");
    run(db, "CREATE TABLE b(x CHECK([bad]))");
    run(db, "CREATE TABLE c(x CHECK(c.\"bad\"))");
    run(db, "CREATE TABLE d(x CHECK(\"a\"\"b\"='a\"b'))");
    run(db, "INSERT INTO d VALUES(5)");
    run(db, "SELECT x FROM d");
    run(db, "CREATE TABLE e(x AS (\"later\"+3), later)");
    run(db, "INSERT INTO e VALUES(5)");
    run(db, "SELECT x FROM e");
}

static void expiry(sqlite3 *db) {
    sqlite3_stmt *s = NULL;
    config(db, SQLITE_DBCONFIG_DQS_DML, -1, 1);
    config(db, SQLITE_DBCONFIG_DQS_DDL, -1, 1);
    assert(sqlite3_prepare_v2(db, "SELECT \"31\"", -1, &s, NULL) == SQLITE_OK);
    config(db, SQLITE_DBCONFIG_DQS_DML, 3, 1);
    printf("{\"same\":%d}\n", sqlite3_expired(s));
    config(db, SQLITE_DBCONFIG_DQS_DML, 0, 0);
    printf("{\"expired\":%d}\n", sqlite3_expired(s));
    int rc = sqlite3_step(s);
    printf("{\"rc\":%d}\n", rc);
    sqlite3_finalize(s);
    run(db, "BEGIN");
    assert(sqlite3_prepare_v2(db, "CREATE TABLE t(x CHECK(x<>\"no\"))", -1, &s, NULL) == SQLITE_OK);
    config(db, SQLITE_DBCONFIG_DQS_DDL, 1, 1);
    printf("{\"same\":%d}\n", sqlite3_expired(s));
    config(db, SQLITE_DBCONFIG_DQS_DDL, 0, 1);
    printf("{\"expired\":%d}\n", sqlite3_expired(s));
    rc = sqlite3_step(s);
    printf("{\"rc\":%d}\n", rc);
    sqlite3_finalize(s);
    run(db, "ROLLBACK");
    config(db, SQLITE_DBCONFIG_DQS_DDL, -1, 1);
    config(db, SQLITE_DBCONFIG_DQS_DML, -1, 1);
}

int main(int argc, char **argv) {
    assert(argc == 3);
    sqlite3 *db = open_db(argv[2]);
    if (!strcmp(argv[1], "expiry")) expiry(db);
    else if (!strcmp(argv[1], "stored")) { stored(argv[2], db); return 0; }
    else if (!strcmp(argv[1], "names")) names(db);
    else if (!strncmp(argv[1], "values-", 7)) nested_values(db, argv[1][7] == '1', argv[1][8] == '1');
    else matrix(db, argv[1][0] == '1', argv[1][1] == '1');
    assert(sqlite3_close(db) == SQLITE_OK);
    return 0;
}
