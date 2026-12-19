/* Compare per-connection defensive mode and its effect on SQL statements. */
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

static void matrix(sqlite3 *db, const char *mode) {
    int defensive = mode[0] == '1';
    run(db, mode[1] == 'w' ? "PRAGMA main.journal_mode=wal" : "PRAGMA main.journal_mode=delete");
    run(db, "CREATE TABLE t(x)");
    run(db, "CREATE TEMP TABLE u(x)");
    config(db, SQLITE_DBCONFIG_DEFENSIVE, -1, 1);
    config(db, SQLITE_DBCONFIG_DEFENSIVE, defensive ? 5 : 0, 1);
    run(db, "PRAGMA schema_version=37");
    run(db, "PRAGMA schema_version");
    run(db, "PRAGMA temp.schema_version=41");
    run(db, "PRAGMA temp.schema_version");
    run(db, "PRAGMA user_version=8");
    run(db, "PRAGMA user_version");
    run(db, "UPDATE sqlite_schema SET sql=sql WHERE 0");
    config(db, SQLITE_DBCONFIG_DEFENSIVE, 1, 0);
    run(db, "PRAGMA main.journal_mode=OFF");
    run(db, "PRAGMA temp.journal_mode=off");
    run(db, "PRAGMA journal_mode=of");
    run(db, "PRAGMA main.journal_mode");
    run(db, "PRAGMA temp.journal_mode");
    run(db, "PRAGMA schema_version=42");
    run(db, "PRAGMA schema_version");
    run(db, "ALTER TABLE t ADD COLUMN b");
    run(db, "PRAGMA schema_version");
    config(db, SQLITE_DBCONFIG_DEFENSIVE, 0, 1);
    run(db, "PRAGMA schema_version=93");
    run(db, "PRAGMA schema_version");
    run(db, "PRAGMA integrity_check");
}

static void prepared(sqlite3 *db) {
    run(db, "PRAGMA journal_mode=delete");
    run(db, "CREATE TABLE t(x)");
    sqlite3_stmt *cookie = NULL, *off = NULL;
    assert(sqlite3_prepare_v2(db, "PRAGMA schema_version=20", -1, &cookie, NULL) == SQLITE_OK);
    assert(sqlite3_prepare_v2(db, "PRAGMA journal_mode=OFF", -1, &off, NULL) == SQLITE_OK);
    config(db, SQLITE_DBCONFIG_DEFENSIVE, 0, 1);
    printf("{\"cookie\":%d,\"off\":%d}\n", sqlite3_expired(cookie), sqlite3_expired(off));
    config(db, SQLITE_DBCONFIG_DEFENSIVE, 1, 1);
    printf("{\"cookie\":%d,\"off\":%d}\n", sqlite3_expired(cookie), sqlite3_expired(off));
    printf("{\"step\":%d}\n", sqlite3_step(cookie));
    sqlite3_reset(cookie);
    printf("{\"step\":%d}\n", sqlite3_step(off));
    sqlite3_finalize(off);
    run(db, "PRAGMA journal_mode");
    run(db, "PRAGMA schema_version");
    config(db, SQLITE_DBCONFIG_DEFENSIVE, 0, 1);
    printf("{\"step\":%d}\n", sqlite3_step(cookie));
    sqlite3_finalize(cookie);
    run(db, "PRAGMA schema_version");
}

static void protected_objects(sqlite3 *db) {
    run(db, "CREATE TABLE t(x)");
    run(db, "CREATE TEMP TABLE u(x)");
    config(db, SQLITE_DBCONFIG_DEFENSIVE, 1, 1);
    run(db, "BEGIN");
    run(db, "INSERT INTO t VALUES(1)");
    run(db, "PRAGMA writable_schema=ON");
    run(db, "UPDATE main.sqlite_schema SET sql=sql WHERE name='t'");
    run(db, "DELETE FROM temp.sqlite_schema WHERE name='u'");
    run(db, "INSERT INTO sqlite_master SELECT * FROM sqlite_master WHERE 0");
    run(db, "DELETE FROM sqlite_dbpage WHERE 0");
    run(db, "SAVEPOINT s");
    run(db, "PRAGMA schema_version=-1");
    run(db, "ALTER TABLE t ADD COLUMN y DEFAULT 5");
    run(db, "PRAGMA schema_version");
    run(db, "ROLLBACK TO s");
    run(db, "RELEASE s");
    run(db, "COMMIT");
    run(db, "SELECT x FROM t");
    run(db, "SELECT sql FROM temp.sqlite_schema WHERE name='u'");
    run(db, "PRAGMA schema_version");
    run(db, "PRAGMA integrity_check");
}

static void aliases(sqlite3 *db, int defensive) {
    run(db, "CREATE TABLE t(x)");
    run(db, "CREATE TEMP TABLE u(x)");
    config(db, SQLITE_DBCONFIG_DEFENSIVE, defensive, 1);
    if (defensive) run(db, "PRAGMA writable_schema=ON");
    else run(db, "PRAGMA writable_schema=OFF");
    run(db, "SELECT name FROM sqlite_temp_schema");
    run(db, "SELECT name FROM temp.sqlite_temp_master");
    run(db, "SELECT name FROM main.sqlite_temp_schema");
    run(db, "SELECT name FROM main.sqlite_temp_master");
    run(db, "BEGIN");
    run(db, "UPDATE sqlite_temp_schema SET sql=sql WHERE name='u'");
    run(db, "UPDATE temp.sqlite_temp_master SET sql=sql WHERE name='u'");
    run(db, "UPDATE main.sqlite_temp_master SET sql=sql WHERE name='t'");
    run(db, "DELETE FROM \"SQLite_Temp_Schema\" WHERE name='u'");
    run(db, "DELETE FROM temp.sqlite_temp_master WHERE 0");
    run(db, "INSERT INTO sqlite_temp_schema SELECT * FROM sqlite_schema WHERE 0");
    run(db, "INSERT INTO [SQLITE_TEMP_MASTER] SELECT * FROM sqlite_schema WHERE 0");
    run(db, "SELECT name FROM temp.sqlite_schema");
    run(db, "SELECT name FROM main.sqlite_master");
    run(db, "ROLLBACK");
    run(db, "PRAGMA temp.integrity_check");
}

static void attached(sqlite3 *db, const char *path) {
    sqlite3_stmt *s = NULL;
    assert(sqlite3_prepare_v2(db, "ATTACH ? AS aux", -1, &s, NULL) == SQLITE_OK);
    assert(sqlite3_bind_text(s, 1, path, -1, SQLITE_STATIC) == SQLITE_OK);
    assert(sqlite3_step(s) == SQLITE_DONE);
    assert(sqlite3_finalize(s) == SQLITE_OK);
    run(db, "PRAGMA main.journal_mode=delete");
    run(db, "PRAGMA aux.journal_mode=wal");
    run(db, "CREATE TABLE aux.t(x)");
    config(db, SQLITE_DBCONFIG_DEFENSIVE, 1, 1);
    run(db, "PRAGMA aux.schema_version=81");
    run(db, "PRAGMA aux.schema_version");
    run(db, "PRAGMA journal_mode=OFF");
    run(db, "PRAGMA aux.journal_mode");
    run(db, "PRAGMA aux.journal_mode=off");
    run(db, "PRAGMA query_only=ON");
    run(db, "PRAGMA aux.schema_version=82");
    run(db, "PRAGMA aux.schema_version");
    run(db, "PRAGMA query_only=OFF");
    config(db, SQLITE_DBCONFIG_DEFENSIVE, 0, 1);
    run(db, "PRAGMA aux.schema_version=83");
    run(db, "PRAGMA aux.schema_version");
    run(db, "PRAGMA main.schema_version");
    run(db, "PRAGMA aux.integrity_check");
}

static void isolation(sqlite3 *db, const char *path) {
    run(db, "CREATE TABLE t(x)");
    config(db, SQLITE_DBCONFIG_DEFENSIVE, 1, 1);
    sqlite3 *other = open_db(path);
    config(other, SQLITE_DBCONFIG_DEFENSIVE, -1, 1);
    run(other, "PRAGMA schema_version=55");
    run(db, "PRAGMA schema_version=99");
    run(db, "PRAGMA schema_version");
    config(other, SQLITE_DBCONFIG_DEFENSIVE, 1, 1);
    config(db, SQLITE_DBCONFIG_DEFENSIVE, 0, 1);
    config(other, SQLITE_DBCONFIG_DEFENSIVE, -1, 1);
    run(other, "PRAGMA schema_version=66");
    run(other, "PRAGMA schema_version");
    assert(sqlite3_close(other) == SQLITE_OK);
}

int main(int argc, char **argv) {
    assert(argc == 4);
    sqlite3 *db = open_db(argv[2]);
    if (!strcmp(argv[1], "prepared")) prepared(db);
    else if (!strcmp(argv[1], "protected")) protected_objects(db);
    else if (!strcmp(argv[1], "aliases")) aliases(db, 0);
    else if (!strcmp(argv[1], "aliases-defensive")) aliases(db, 1);
    else if (!strcmp(argv[1], "attached")) attached(db, argv[3]);
    else if (!strcmp(argv[1], "isolation")) isolation(db, argv[2]);
    else matrix(db, argv[1]);
    assert(sqlite3_close(db) == SQLITE_OK);
    return 0;
}
