/* Compare ALTER execution, stored text and reopened expressions under both DQS flags. */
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
            if (row++) putchar(',');
            if (sqlite3_column_type(s, 0) == SQLITE_NULL) {
                printf("null");
            } else {
                const unsigned char *text = sqlite3_column_text(s, 0);
                putchar('"');
                for (int i = 0; i < sqlite3_column_bytes(s, 0); i++) printf("%02x", text[i]);
                putchar('"');
            }
        }
    }
    printf("],\"rc\":%d}\n", rc);
    sqlite3_finalize(s);
}

static void add(sqlite3 *db) {
    run(db, "CREATE TABLE t(x)");
    run(db, "INSERT INTO t VALUES('ok')");
    run(db, "ALTER TABLE t ADD COLUMN y TEXT CHECK(y<>\"no\")");
    run(db, "INSERT INTO t(x,y) VALUES(2,'no')");
    run(db, "ALTER TABLE t ADD COLUMN z AS (x+\"3\")");
    run(db, "SELECT z FROM t");
    run(db, "ALTER TABLE t ADD COLUMN w TEXT DEFAULT \"13\"");
    run(db, "SELECT w FROM t");
    run(db, "PRAGMA integrity_check");
}

static void rename_table(sqlite3 *db) {
    run(db, "BEGIN");
    run(db, "ALTER TABLE t RENAME TO u");
    run(db, "SELECT count(*) FROM sqlite_schema WHERE name='u'");
    run(db, "SELECT y FROM u");
    run(db, "SELECT sql FROM sqlite_schema ORDER BY name");
    run(db, "ROLLBACK");
    run(db, "SELECT sql FROM sqlite_schema ORDER BY name");
    run(db, "ALTER TABLE t RENAME COLUMN x TO z");
    run(db, "SELECT y FROM t");
    run(db, "INSERT INTO t(z) VALUES('no')");
    run(db, "INSERT INTO t(z) VALUES(4)");
    run(db, "SELECT z FROM t INDEXED BY i WHERE z+'2'=6");
    run(db, "SELECT count(*) FROM sqlite_schema WHERE instr(sql,'\"no\"')>0");
    run(db, "SELECT count(*) FROM sqlite_schema WHERE instr(sql,'''no''')>0");
}

static void capture(sqlite3 *db) {
    run(db, "CREATE TABLE t(x, y AS (\"x\"||\"O'Brien\"), CHECK(x<>\"no\" /* \"no\" */))");
    run(db, "CREATE INDEX i ON t(\"x\"||\"a\"\"b\")");
    run(db, "CREATE INDEX p ON t(x) WHERE \"x\"<>\"no\"");
    run(db, "CREATE TABLE other(a CHECK(a<>\"no\"))");
    run(db, "INSERT INTO t VALUES('ok')");
    run(db, "SAVEPOINT s");
    run(db, "ALTER TABLE t RENAME COLUMN x TO \"no\"");
    run(db, "SELECT sql FROM sqlite_schema ORDER BY name");
    run(db, "SELECT y FROM t");
    run(db, "INSERT INTO t VALUES('no')");
    run(db, "ROLLBACK TO s");
    run(db, "SELECT sql FROM sqlite_schema ORDER BY name");
    run(db, "RELEASE s");
    run(db, "ALTER TABLE t RENAME COLUMN x TO \"no\"");
    run(db, "SELECT sql FROM sqlite_schema ORDER BY name");
    run(db, "SELECT y FROM t INDEXED BY i");
    run(db, "PRAGMA integrity_check");
}

static void catalogs(sqlite3 *db, const char *path) {
    sqlite3_stmt *s = NULL;
    assert(sqlite3_prepare_v2(db, "ATTACH ? AS aux", -1, &s, NULL) == SQLITE_OK);
    assert(sqlite3_bind_text(s, 1, path, -1, SQLITE_STATIC) == SQLITE_OK);
    assert(sqlite3_step(s) == SQLITE_DONE);
    assert(sqlite3_finalize(s) == SQLITE_OK);
    run(db, "CREATE TABLE main.t(x, tag, CHECK(\"tag\"<>\"main\"))");
    run(db, "CREATE TABLE aux.t(x CHECK(\"x\"<>\"tag\"))");
    run(db, "CREATE INDEX aux.i ON t(x||\"tag\")");
    run(db, "CREATE TEMP TABLE t(x CHECK(\"x\"<>\"temporary\"))");
    run(db, "ALTER TABLE aux.t RENAME COLUMN x TO z");
    run(db, "SELECT sql FROM aux.sqlite_schema ORDER BY name");
    run(db, "SELECT sql FROM main.sqlite_schema ORDER BY name");
    run(db, "SELECT sql FROM temp.sqlite_schema ORDER BY name");
    run(db, "INSERT INTO aux.t VALUES('tag')");
    run(db, "ALTER TABLE main.t RENAME COLUMN x TO z");
    run(db, "SELECT sql FROM main.sqlite_schema ORDER BY name");
    run(db, "SELECT sql FROM temp.sqlite_schema ORDER BY name");
    run(db, "INSERT INTO main.t VALUES(1,'main')");
    run(db, "INSERT INTO temp.t VALUES('temporary')");
}

static void undo(sqlite3 *db) {
    run(db, "CREATE TABLE t(x)");
    run(db, "CREATE TEMP TABLE u(a CHECK(a<>\"no\"))");
    run(db, "CREATE INDEX temp.i ON u(a||\"tag\")");
    run(db, "PRAGMA temp.schema_version");
    run(db, "BEGIN");
    run(db, "INSERT INTO t VALUES('prior')");
    config(db, SQLITE_DBCONFIG_DQS_DDL, 0, 1);
    run(db, "ALTER TABLE t RENAME x TO y");
    run(db, "SELECT sql FROM sqlite_schema ORDER BY name");
    run(db, "SELECT sql FROM temp.sqlite_schema ORDER BY name");
    run(db, "SELECT * FROM t");
    config(db, SQLITE_DBCONFIG_DQS_DDL, 1, 1);
    run(db, "SAVEPOINT s");
    run(db, "ALTER TABLE t RENAME x TO z");
    run(db, "SELECT sql FROM sqlite_schema ORDER BY name");
    run(db, "SELECT sql FROM temp.sqlite_schema ORDER BY name");
    run(db, "PRAGMA temp.schema_version");
    run(db, "ROLLBACK TO s");
    run(db, "RELEASE s");
    run(db, "SELECT sql FROM sqlite_schema ORDER BY name");
    run(db, "SELECT sql FROM temp.sqlite_schema ORDER BY name");
    run(db, "COMMIT");
    run(db, "SELECT * FROM t");
    run(db, "INSERT INTO u VALUES('no')");
}

static void drop_column(sqlite3 *db, const char *mode, const char *path) {
    if (!strcmp(mode, "drop-first")) {
        run(db, "CREATE TABLE t(extra, x CHECK(\"x\"<>\"no\"), y AS (x||\"tag\") STORED)");
    } else if (!strcmp(mode, "drop-last")) {
        run(db, "CREATE TABLE t(x CHECK(\"x\"<>\"O'Brien\"), y AS (x||\"a\"\"b\") STORED, extra)");
    } else {
        run(db, "CREATE TABLE t(x CHECK(x<>\"no\"), extra, y AS (x||\"tag\") STORED)");
    }
    run(db, "CREATE INDEX i ON t(x||\"idx\")");
    run(db, "CREATE INDEX p ON t(x) WHERE x<>\"bad\"");
    run(db, "CREATE TABLE other(a CHECK(a<>\"untouched\"))");
    run(db, "CREATE TEMP TABLE u(a CHECK(a<>\"temp\"))");
    run(db, "INSERT INTO t(x,extra) VALUES('yes','old')");
    run(db, "INSERT INTO t(x,extra) VALUES('second','discard')");
    config(db, SQLITE_DBCONFIG_DQS_DML, mode[5]!='0', 1);
    config(db, SQLITE_DBCONFIG_DQS_DDL, mode[6]!='0', 1);
    run(db, "SAVEPOINT s");
    run(db, "ALTER TABLE t DROP COLUMN extra");
    run(db, "SELECT sql FROM sqlite_schema ORDER BY name");
    run(db, "SELECT sql FROM temp.sqlite_schema");
    run(db, "SELECT y FROM t INDEXED BY i ORDER BY rowid");
    run(db, "ROLLBACK TO s");
    run(db, "RELEASE s");
    run(db, "SELECT sql FROM sqlite_schema ORDER BY name");
    run(db, "SELECT sql FROM temp.sqlite_schema");
    run(db, "SELECT extra FROM t ORDER BY rowid");
    run(db, "ALTER TABLE t DROP COLUMN extra");
    run(db, "SELECT sql FROM sqlite_schema ORDER BY name");
    run(db, "SELECT sql FROM temp.sqlite_schema");
    run(db, "INSERT INTO t VALUES('new')");
    run(db, "SELECT y FROM t INDEXED BY i ORDER BY rowid");
    run(db, "PRAGMA integrity_check");
    assert(sqlite3_close(db) == SQLITE_OK);
    db = open_db(path);
    config(db, SQLITE_DBCONFIG_DQS_DML, 0, 1);
    config(db, SQLITE_DBCONFIG_DQS_DDL, 0, 1);
    run(db, "SELECT sql FROM sqlite_schema ORDER BY name");
    run(db, "SELECT y FROM t INDEXED BY p WHERE x<>'bad' ORDER BY rowid");
    run(db, "INSERT INTO t(x) VALUES('no')");
    run(db, "INSERT INTO t(x) VALUES('O''Brien')");
    run(db, "PRAGMA integrity_check");
    assert(sqlite3_close(db) == SQLITE_OK);
}

static void objects(sqlite3 *db, const char *mode, const char *path) {
    int rename = mode[0] == 'c';
    const char *alter = rename ? "ALTER TABLE t RENAME x TO tag" : "ALTER TABLE t DROP COLUMN extra";
    const char *insert = rename ? "INSERT INTO t VALUES('new',42)" : "INSERT INTO t VALUES('new')";
    run(db, "CREATE TABLE t(x, extra)");
    run(db, "CREATE TABLE log(v)");
    run(db, "CREATE VIEW v AS SELECT x||\"tag\" AS val FROM t");
    run(db, "CREATE TRIGGER tr AFTER INSERT ON t BEGIN INSERT INTO log VALUES(new.x||\"tag\"); END");
    run(db, "INSERT INTO t VALUES('yes','old')");
    config(db, SQLITE_DBCONFIG_DQS_DML, mode[1]=='1', 1);
    config(db, SQLITE_DBCONFIG_DQS_DDL, mode[2]=='1', 1);
    run(db, "BEGIN");
    run(db, alter);
    run(db, "SELECT sql FROM sqlite_schema ORDER BY name");
    run(db, "SELECT val FROM v ORDER BY val");
    run(db, "ROLLBACK");
    run(db, "SELECT sql FROM sqlite_schema ORDER BY name");
    run(db, alter);
    run(db, "SELECT sql FROM sqlite_schema ORDER BY name");
    run(db, insert);
    run(db, "SELECT val FROM v ORDER BY val");
    run(db, "SELECT v FROM log ORDER BY rowid");
    run(db, "PRAGMA integrity_check");
    assert(sqlite3_close(db) == SQLITE_OK);
    db = open_db(path);
    config(db, SQLITE_DBCONFIG_DQS_DML, 0, 1);
    config(db, SQLITE_DBCONFIG_DQS_DDL, 0, 1);
    run(db, "SELECT sql FROM sqlite_schema ORDER BY name");
    run(db, insert);
    run(db, "SELECT val FROM v ORDER BY val");
    run(db, "SELECT v FROM log ORDER BY rowid");
    run(db, "PRAGMA integrity_check");
    assert(sqlite3_close(db) == SQLITE_OK);
}

static void scopes(sqlite3 *db) {
    run(db, "CREATE TABLE t(x, extra)");
    run(db, "CREATE TABLE log(v)");
    run(db, "CREATE TABLE src(tag)");
    run(db, "INSERT INTO src VALUES('real')");
    run(db, "CREATE VIEW v AS SELECT \"x\"||\"tag\"||\"O'Brien\" AS val FROM t /* \"tag\" */");
    run(db, "CREATE VIEW w AS SELECT \"val\"||\"a\"\"b\" AS out FROM v ORDER BY \"out\"");
    run(db, "CREATE VIEW z AS SELECT \"tag\" FROM src");
    run(db, "CREATE TRIGGER tr AFTER INSERT ON t WHEN NEW.\"x\"<>\"skip\" BEGIN "
            "INSERT INTO log SELECT NEW.\"x\"||\"tag\" FROM src; "
            "INSERT INTO log VALUES(NEW.x||\"tag\"); END");
    run(db, "INSERT INTO t VALUES('one',42)");
    run(db, "ALTER TABLE t DROP COLUMN extra");
    run(db, "SELECT sql FROM sqlite_schema ORDER BY name");
    run(db, "ALTER TABLE t RENAME x TO tag");
    run(db, "SELECT sql FROM sqlite_schema ORDER BY name");
    config(db, SQLITE_DBCONFIG_DQS_DML, 0, 1);
    run(db, "INSERT INTO t VALUES('two')");
    run(db, "INSERT INTO t VALUES('skip')");
    run(db, "SELECT out FROM w ORDER BY out");
    run(db, "SELECT tag FROM z");
    run(db, "SELECT v FROM log ORDER BY rowid");
    run(db, "PRAGMA integrity_check");
}

static void sources(sqlite3 *db, const char *mode) {
    run(db, "CREATE TABLE t(x, extra)");
    run(db, "CREATE TABLE log(v)");
    run(db, "CREATE TABLE src(a)");
    run(db, "CREATE VIEW z AS SELECT a AS val FROM src");
    run(db, "INSERT INTO src VALUES('data')");
    if (mode[0] == 'a')
        run(db, "CREATE TRIGGER tr AFTER INSERT ON t BEGIN INSERT INTO log SELECT \"a\"||\"tag\" AS out FROM src ORDER BY \"out\"; END");
    if (mode[0] == 'z')
        run(db, "CREATE TRIGGER tr AFTER INSERT ON t BEGIN INSERT INTO log SELECT \"val\"||\"tag\" FROM z; END");
    if (mode[0] == 's')
        run(db, "CREATE TRIGGER tr AFTER INSERT ON t BEGIN INSERT INTO log SELECT \"a\"||\"tag\" FROM (SELECT a FROM src); END");
    if (mode[0] == 'w')
        run(db, "CREATE TRIGGER tr AFTER INSERT ON t BEGIN INSERT INTO log WITH q(v) AS (SELECT a FROM src) SELECT \"v\"||\"tag\" FROM q; END");
    run(db, "INSERT INTO t VALUES('yes','old')");
    run(db, mode[1] == 'r' ? "ALTER TABLE t RENAME x TO tag" : "ALTER TABLE t DROP COLUMN extra");
    run(db, "SELECT sql FROM sqlite_schema ORDER BY name");
    run(db, "INSERT INTO t DEFAULT VALUES");
    run(db, "SELECT v FROM log ORDER BY rowid");
    run(db, "PRAGMA integrity_check");
}

static void temp_views(sqlite3 *db, const char *mode, const char *path) {
    const char *alter = mode[0] == 'm'
        ? "ALTER TABLE main.t RENAME x TO tag"
        : "ALTER TABLE aux.t RENAME x TO tag";
    sqlite3_stmt *s = NULL;
    assert(sqlite3_prepare_v2(db, "ATTACH ? AS aux", -1, &s, NULL) == SQLITE_OK);
    assert(sqlite3_bind_text(s, 1, path, -1, SQLITE_STATIC) == SQLITE_OK);
    assert(sqlite3_step(s) == SQLITE_DONE);
    assert(sqlite3_finalize(s) == SQLITE_OK);
    run(db, "CREATE TABLE main.t(x, extra)");
    run(db, "CREATE TABLE aux.t(x, extra)");
    run(db, "INSERT INTO main.t VALUES('main',11)");
    run(db, "INSERT INTO aux.t VALUES('aux',12)");
    if (mode[1] == 's') {
        run(db, "CREATE TEMP TABLE t(x, extra)");
        run(db, "INSERT INTO temp.t VALUES('temp',13)");
    }
    run(db, "CREATE TEMP VIEW z AS SELECT \"x\"||\"tag\" AS val FROM main.t");
    run(db, "CREATE TEMP VIEW a AS SELECT \"x\"||\"tag\" AS val FROM aux.t");
    run(db, "CREATE TEMP VIEW b AS SELECT \"x\"||\"tag\" AS val FROM t");
    run(db, "PRAGMA temp.schema_version");
    run(db, "BEGIN");
    run(db, alter);
    run(db, "SELECT sql FROM temp.sqlite_schema ORDER BY name");
    run(db, "ROLLBACK");
    run(db, "SELECT sql FROM temp.sqlite_schema ORDER BY name");
    run(db, alter);
    run(db, "PRAGMA temp.schema_version");
    run(db, "SELECT sql FROM temp.sqlite_schema ORDER BY name");
    config(db, SQLITE_DBCONFIG_DQS_DML, 0, 1);
    run(db, "SELECT val FROM z");
    run(db, "SELECT val FROM a");
    run(db, "SELECT val FROM b");
    run(db, "PRAGMA integrity_check");
}

static void temp_trigger(sqlite3 *db, int rename) {
    const char *alter = rename ? "ALTER TABLE t RENAME x TO tag" : "ALTER TABLE t DROP COLUMN extra";
    run(db, "CREATE TABLE t(x, extra)");
    run(db, "CREATE TABLE log(v)");
    run(db, "CREATE TEMP VIEW z AS SELECT \"x\"||\"tag\" AS val FROM main.t");
    run(db, "CREATE TEMP TRIGGER tr AFTER INSERT ON main.t BEGIN INSERT INTO log VALUES(new.x||\"tag\"); END");
    run(db, "INSERT INTO t VALUES('yes','old')");
    run(db, "PRAGMA temp.schema_version");
    run(db, "BEGIN");
    run(db, alter);
    run(db, "ROLLBACK");
    run(db, "SELECT sql FROM temp.sqlite_schema ORDER BY name");
    run(db, alter);
    run(db, "PRAGMA temp.schema_version");
    run(db, "SELECT sql FROM temp.sqlite_schema ORDER BY name");
    config(db, SQLITE_DBCONFIG_DQS_DML, 0, 1);
    run(db, rename ? "INSERT INTO t VALUES('next',0)" : "INSERT INTO t VALUES('next')");
    run(db, "SELECT val FROM z ORDER BY val");
    run(db, "SELECT v FROM log ORDER BY rowid");
    run(db, "PRAGMA integrity_check");
}

int main(int argc, char **argv) {
    assert(argc == 4);
    sqlite3 *db = open_db(argv[2]);
    if ((argv[1][0] == 'v' || argv[1][0] == 'c') && strlen(argv[1]) == 3) {
        objects(db, argv[1], argv[2]);
        return 0;
    }
    if (!strncmp(argv[1], "temp-", 5)) {
        const char *mode = argv[1] + 5;
        if (mode[0] == 'r' || mode[0] == 'd') temp_trigger(db, mode[0] == 'r');
        else temp_views(db, mode, argv[3]);
        assert(sqlite3_close(db) == SQLITE_OK);
        return 0;
    }
    if (!strncmp(argv[1], "source-", 7)) {
        sources(db, argv[1] + 7);
        assert(sqlite3_close(db) == SQLITE_OK);
        return 0;
    }
    if (!strcmp(argv[1], "scopes")) {
        scopes(db);
        assert(sqlite3_close(db) == SQLITE_OK);
        return 0;
    }
    if (!strncmp(argv[1], "drop-", 5)) {
        drop_column(db, argv[1], argv[2]);
        return 0;
    }
    if (!strcmp(argv[1], "capture") || !strcmp(argv[1], "catalogs")) {
        if (!strcmp(argv[1], "capture")) capture(db);
        else catalogs(db, argv[3]);
        assert(sqlite3_close(db) == SQLITE_OK);
        return 0;
    }
    if (!strcmp(argv[1], "undo")) {
        undo(db);
        assert(sqlite3_close(db) == SQLITE_OK);
        return 0;
    }
    int rename = argv[1][0] == 'r';
    if (rename) {
        run(db, "CREATE TABLE t(x CHECK(x<>\"no\"), y AS (x+\"4\") STORED)");
        run(db, "CREATE INDEX i ON t(x+\"2\")");
        run(db, "CREATE INDEX p ON t(x) WHERE x<>\"no\"");
        run(db, "INSERT INTO t VALUES(3)");
    }
    config(db, SQLITE_DBCONFIG_DQS_DML, argv[1][1]=='1', 1);
    config(db, SQLITE_DBCONFIG_DQS_DDL, argv[1][2]=='1', 1);
    if (rename) rename_table(db);
    else add(db);
    run(db, "SELECT sql FROM sqlite_schema ORDER BY name");
    assert(sqlite3_close(db) == SQLITE_OK);
    db = open_db(argv[2]);
    config(db, SQLITE_DBCONFIG_DQS_DML, 0, 1);
    config(db, SQLITE_DBCONFIG_DQS_DDL, 0, 1);
    run(db, "SELECT sql FROM sqlite_schema ORDER BY name");
    run(db, "SELECT y FROM t ORDER BY rowid");
    run(db, "PRAGMA integrity_check");
    if (rename) {
        run(db, "INSERT INTO t VALUES('no')");
        run(db, "SELECT y FROM t INDEXED BY i ORDER BY y");
    } else {
        run(db, "INSERT INTO t(x,y) VALUES(9,'no')");
        run(db, "SELECT z FROM t ORDER BY rowid");
    }
    assert(sqlite3_close(db) == SQLITE_OK);
    return 0;
}
