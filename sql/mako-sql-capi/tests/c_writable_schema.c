/* Compare writable schema controls, catalog changes, reloads and repairs. */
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

static void config_matrix(sqlite3 *db, const char *mode) {
    int defensive = mode[0] == '1';
    int writable = mode[1] == '1';
    run(db, "CREATE TABLE t(x)");
    run(db, "CREATE TEMP TABLE u(x)");
    config(db, SQLITE_DBCONFIG_DEFENSIVE, -1, 1);
    config(db, SQLITE_DBCONFIG_WRITABLE_SCHEMA, -1, 1);
    config(db, SQLITE_DBCONFIG_DEFENSIVE, defensive, 1);
    config(db, SQLITE_DBCONFIG_WRITABLE_SCHEMA, writable, 1);
    run(db, "PRAGMA writable_schema");
    run(db, "PRAGMA schema_version=37");
    run(db, "PRAGMA schema_version");
    run(db, "PRAGMA temp.schema_version=41");
    run(db, "PRAGMA temp.schema_version");
    run(db, "PRAGMA user_version=8");
    run(db, "PRAGMA user_version");
    run(db, "UPDATE sqlite_schema SET sql=sql WHERE 0");
    run(db, "DELETE FROM temp.sqlite_schema WHERE 0");
    run(db, "PRAGMA writable_schema=ON");
    config(db, SQLITE_DBCONFIG_WRITABLE_SCHEMA, -1, 1);
    run(db, "UPDATE sqlite_schema SET sql=sql WHERE 0");
    config(db, SQLITE_DBCONFIG_DEFENSIVE, !defensive, 1);
    run(db, "UPDATE sqlite_schema SET sql=sql WHERE 0");
    run(db, "PRAGMA schema_version=93");
    run(db, "PRAGMA schema_version");
    run(db, "PRAGMA writable_schema=OFF");
    config(db, SQLITE_DBCONFIG_WRITABLE_SCHEMA, -1, 1);
    run(db, "ALTER TABLE t ADD COLUMN b");
    run(db, "PRAGMA schema_version");
    run(db, "PRAGMA integrity_check");
}

static void aliases(sqlite3 *db, int defensive) {
    run(db, "CREATE TABLE t(x)");
    run(db, "CREATE TEMP TABLE u(x)");
    run(db, "INSERT INTO t VALUES(71)");
    run(db, "INSERT INTO u VALUES(82)");
    run(db, "BEGIN");
    config(db, SQLITE_DBCONFIG_WRITABLE_SCHEMA, 1, 1);
    config(db, SQLITE_DBCONFIG_DEFENSIVE, defensive, 1);
    run(db, "PRAGMA writable_schema");
    run(db, "UPDATE sqlite_temp_master SET sql='CREATE TABLE u(z)' WHERE name='u'");
    run(db, "SELECT changes()");
    run(db, "UPDATE sqlite_master SET sql='CREATE TABLE t(y)' WHERE name='t'");
    run(db, "SELECT changes()");
    run(db, "SELECT sql FROM temp.sqlite_schema WHERE name='u'");
    run(db, "SELECT sql FROM main.sqlite_schema WHERE name='t'");
    run(db, "PRAGMA writable_schema=reset");
    run(db, "SELECT x FROM t");
    run(db, "SELECT y FROM t");
    run(db, "SELECT x FROM u");
    run(db, "SELECT z FROM u");
    run(db, "COMMIT");
    run(db, "PRAGMA writable_schema");
    run(db, "PRAGMA integrity_check");
    run(db, "PRAGMA temp.integrity_check");
}

static void edit(sqlite3 *db, int reset, int rollback) {
    run(db, "CREATE TABLE t(x)");
    run(db, "INSERT INTO t VALUES(32)");
    run(db, "BEGIN");
    config(db, SQLITE_DBCONFIG_WRITABLE_SCHEMA, 1, 1);
    run(db, "PRAGMA writable_schema");
    run(db, "UPDATE sqlite_schema SET sql='CREATE TABLE t(y)' WHERE name='t'");
    run(db, "SELECT changes()");
    run(db, "SELECT sql FROM sqlite_schema WHERE name='t'");
    run(db, "SELECT x FROM t");
    run(db, "SELECT y FROM t");
    run(db, "PRAGMA schema_version");
    run(db, reset ? "PRAGMA writable_schema=RESET" : "PRAGMA writable_schema=OFF");
    run(db, "PRAGMA writable_schema");
    run(db, "SELECT x FROM t");
    run(db, "SELECT y FROM t");
    run(db, rollback ? "ROLLBACK" : "COMMIT");
    run(db, "SELECT x FROM t");
    run(db, "SELECT y FROM t");
    run(db, "PRAGMA schema_version");
    run(db, "SELECT sql FROM sqlite_schema WHERE name='t'");
    run(db, "PRAGMA integrity_check");
}

static void prepared(sqlite3 *db) {
    sqlite3_stmt *s = NULL;
    run(db, "CREATE TABLE t(x)");
    run(db, "INSERT INTO t VALUES (1)");
    config(db, SQLITE_DBCONFIG_WRITABLE_SCHEMA, 3, 0);
    int rc = sqlite3_prepare_v2(db, "UPDATE sqlite_schema SET sql='CREATE TABLE t(y)' WHERE name='t'", -1, &s, NULL);
    printf("{\"prepare\":%d}\n", rc);
    config(db, SQLITE_DBCONFIG_WRITABLE_SCHEMA, 1, 1);
    printf("{\"expired\":%d}\n", s ? sqlite3_expired(s) : -1);
    config(db, SQLITE_DBCONFIG_DEFENSIVE, 1, 1);
    printf("{\"expired\":%d}\n", s ? sqlite3_expired(s) : -1);
    printf("{\"step\":%d}\n", s ? sqlite3_step(s) : -1);
    sqlite3_finalize(s);
    run(db, "SELECT sql FROM sqlite_schema WHERE name='t'");
    config(db, SQLITE_DBCONFIG_DEFENSIVE, 0, 1);
    run(db, "PRAGMA query_only=ON");
    run(db, "UPDATE sqlite_schema SET sql=sql");
    run(db, "PRAGMA query_only=OFF");
    run(db, "PRAGMA writable_schema=OFF");
    run(db, "UPDATE sqlite_schema SET sql=sql");
    run(db, "SELECT x FROM t");
}

static void attached(sqlite3 *db, const char *path) {
    sqlite3_stmt *s = NULL;
    assert(sqlite3_prepare_v2(db, "ATTACH ? AS aux", -1, &s, NULL) == SQLITE_OK);
    assert(sqlite3_bind_text(s, 1, path, -1, SQLITE_STATIC) == SQLITE_OK);
    assert(sqlite3_step(s) == SQLITE_DONE);
    assert(sqlite3_finalize(s) == SQLITE_OK);
    run(db, "CREATE TABLE aux.t(x)");
    run(db, "CREATE TABLE t(x)");
    run(db, "INSERT INTO aux.t VALUES (2)");
    run(db, "INSERT INTO t VALUES (3)");
    run(db, "BEGIN");
    run(db, "PRAGMA aux.writable_schema=ON");
    run(db, "PRAGMA writable_schema");
    run(db, "UPDATE aux.sqlite_schema SET sql='CREATE TABLE t(y)' WHERE name='t'");
    run(db, "SELECT changes()");
    run(db, "SELECT sql FROM aux.sqlite_schema WHERE name='t'");
    run(db, "PRAGMA writable_schema=RESET");
    run(db, "SELECT x FROM aux.t");
    run(db, "SELECT y FROM aux.t");
    run(db, "SELECT x FROM main.t");
    run(db, "COMMIT");
    run(db, "PRAGMA aux.integrity_check");
    run(db, "SELECT y FROM aux.t");
    run(db, "SELECT x FROM main.t");
}

static void repair(sqlite3 *db, const char *mode) {
    run(db, "CREATE TABLE t(x)");
    run(db, "INSERT INTO t VALUES(7)");
    run(db, "PRAGMA writable_schema=ON");
    if (!strcmp(mode, "repair-null")) {
        run(db, "UPDATE sqlite_schema SET sql=NULL WHERE name='t'");
    } else if (!strcmp(mode, "repair-syntax")) {
        run(db, "UPDATE sqlite_schema SET sql='CREATE TABLE t(' WHERE name='t'");
    } else {
        run(db, "UPDATE sqlite_schema SET sql='SELECT 1' WHERE name='t'");
    }
    run(db, "PRAGMA writable_schema=RESET");
    run(db, "SELECT x FROM t");
    run(db, "SELECT 42");
    run(db, "PRAGMA writable_schema=ON");
    run(db, "SELECT name FROM sqlite_schema");
    run(db, "UPDATE sqlite_schema SET sql='CREATE TABLE t(x)' WHERE name='t'");
    run(db, "PRAGMA writable_schema=RESET");
    run(db, "SELECT x FROM t");
    run(db, "PRAGMA integrity_check");
}

static void view_row(sqlite3 *db) {
    run(db, "CREATE TABLE t(x)");
    run(db, "INSERT INTO t VALUES(7)");
    run(db, "PRAGMA writable_schema=ON");
    run(db, "INSERT INTO sqlite_schema(rowid,type,name,tbl_name,rootpage,sql)"
            " VALUES(40,'view','v','v',0,'CREATE VIEW v AS SELECT x+1 AS y FROM t')");
    run(db, "SELECT changes()");
    run(db, "SELECT last_insert_rowid()");
    run(db, "PRAGMA writable_schema=RESET");
    run(db, "SELECT y FROM v");
    run(db, "PRAGMA writable_schema=ON");
    run(db, "DELETE FROM sqlite_master WHERE name='v'");
    run(db, "SELECT changes()");
    run(db, "PRAGMA writable_schema=RESET");
    run(db, "SELECT y FROM v");
    run(db, "SELECT x FROM t");
    run(db, "PRAGMA integrity_check");
}

static void identity(sqlite3 *db, const char *path, const char *mode) {
    run(db, "CREATE TABLE t(x)");
    run(db, "CREATE TABLE other(x)");
    run(db, "INSERT INTO t VALUES(7)");
    if (!strncmp(mode, "view-", 5)) {
        run(db, "CREATE VIEW obj AS SELECT x FROM t");
    } else if (!strncmp(mode, "index-", 6)) {
        run(db, "CREATE INDEX obj ON t(x)");
    } else if (!strncmp(mode, "trigger-", 8)) {
        run(db, "CREATE TRIGGER obj AFTER INSERT ON t BEGIN SELECT 1; END");
    } else {
        run(db, "CREATE TABLE obj(x)");
    }
    run(db, "PRAGMA writable_schema=ON");
    if (strstr(mode, "-stmt")) {
        run(db, "UPDATE sqlite_schema SET sql='SELECT 1' WHERE name='obj'");
    } else if (strstr(mode, "-syntax")) {
        run(db, "UPDATE sqlite_schema SET sql='CREATE INDEX obj ON t(' WHERE name='obj'");
    } else if (strstr(mode, "-case")) {
        run(db, "UPDATE sqlite_schema SET name='OBJ',tbl_name=upper(tbl_name) WHERE name='obj'");
    } else if (strstr(mode, "-owner")) {
        run(db, "UPDATE sqlite_schema SET tbl_name='other' WHERE name='obj'");
    } else if (strstr(mode, "-sql")) {
        run(db, "UPDATE sqlite_schema SET sql=replace(sql,'obj','obj2') WHERE name='obj'");
    } else {
        run(db, "UPDATE sqlite_schema SET name='different' WHERE name='obj'");
    }
    assert(sqlite3_close(db) == SQLITE_OK);
    db = NULL;
    int rc = sqlite3_open(path, &db);
    printf("{\"open\":%d}\n", rc);
    if (rc == SQLITE_OK) {
        run(db, "SELECT 42");
        run(db, "SELECT x FROM t");
        run(db, "PRAGMA writable_schema=ON");
        run(db, "SELECT count(*) FROM sqlite_schema");
        if (strstr(mode, "-stmt") || strstr(mode, "-syntax")) {
            if (!strncmp(mode, "index-", 6)) {
                run(db, "UPDATE sqlite_schema SET sql='CREATE INDEX obj ON t(x)' WHERE name='obj'");
            } else if (!strncmp(mode, "view-", 5)) {
                run(db, "UPDATE sqlite_schema SET sql='CREATE VIEW obj AS SELECT x FROM t' WHERE name='obj'");
            } else {
                run(db, "UPDATE sqlite_schema SET sql='CREATE TRIGGER obj AFTER INSERT ON t "
                    "BEGIN SELECT 1; END' WHERE name='obj'");
            }
        } else if (!strncmp(mode, "table-", 6) || !strncmp(mode, "view-", 5)) {
            run(db, "UPDATE sqlite_schema SET name='obj',tbl_name='obj',"
                "sql=replace(sql,'obj2','obj') WHERE name NOT IN ('t','other')");
        } else {
            run(db, "UPDATE sqlite_schema SET name='obj',tbl_name='t',"
                "sql=replace(sql,'obj2','obj') WHERE name NOT IN ('t','other')");
        }
        run(db, "PRAGMA writable_schema=RESET");
        run(db, "SELECT x FROM t");
        run(db, "PRAGMA integrity_check");
    }
    assert(sqlite3_close(db) == SQLITE_OK);
}

int main(int argc, char **argv) {
    assert(argc == 4);
    sqlite3 *db = open_db(argv[2]);
    const char *mode = argv[1];
    if (!strncmp(mode, "identity-", 9)) {
        identity(db, argv[2], mode + 9);
        return 0;
    }
    if (!strcmp(mode, "view-row")) {
        view_row(db);
    } else if (!strncmp(mode, "repair-", 7)) {
        repair(db, mode);
    } else if (!strcmp(mode, "prepared")) {
        prepared(db);
    } else if (!strcmp(mode, "attached")) {
        attached(db, argv[3]);
    } else if (!strncmp(mode, "aliases", 7)) {
        aliases(db, !strcmp(mode, "aliases-defensive"));
    } else if (mode[0] == '0' || mode[0] == '1') {
        config_matrix(db, mode);
    } else {
        edit(db, !strncmp(mode, "reset-", 6), strstr(mode, "rollback") != NULL);
        assert(sqlite3_close(db) == SQLITE_OK);
        db = open_db(argv[2]);
        run(db, "SELECT x FROM t");
        run(db, "SELECT y FROM t");
        run(db, "SELECT sql FROM sqlite_schema WHERE name='t'");
        run(db, "PRAGMA integrity_check");
    }
    assert(sqlite3_close(db) == SQLITE_OK);
    return 0;
}
