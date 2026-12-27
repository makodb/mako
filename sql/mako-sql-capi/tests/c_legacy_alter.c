/* One fixture for SQLite and Mako. Compare stored text and live resolution. */
#include <sqlite3.h>
#include <assert.h>
#include <stdio.h>
#include <string.h>

static sqlite3 *open_db(const char *path) {
    sqlite3 *db = NULL;
    assert(sqlite3_open(path, &db) == SQLITE_OK);
    return db;
}

static void execute(sqlite3 *db, const char *sql) {
    int rc = sqlite3_exec(db, sql, NULL, NULL, NULL);
    if (rc) fprintf(stderr, "%s: %d %s\n", sql, rc, sqlite3_errmsg(db));
    assert(rc == SQLITE_OK);
}

static sqlite3_stmt *prepare(sqlite3 *db, const char *sql) {
    sqlite3_stmt *s = NULL;
    int rc = sqlite3_prepare_v2(db, sql, -1, &s, NULL);
    if (rc) fprintf(stderr, "%s: %d %s\n", sql, rc, sqlite3_errmsg(db));
    assert(rc == SQLITE_OK && s);
    return s;
}

/* A legacy view or trigger body may deliberately reference a missing table.
 * Capture primary errors alongside exact row and column boundaries. */
static void report(sqlite3 *db, const char *sql) {
    sqlite3_stmt *s = NULL;
    int rc = sqlite3_prepare_v2(db, sql, -1, &s, NULL);
    printf("{\"rows\":[");
    int row = 0;
    if (rc == SQLITE_OK) {
        while ((rc = sqlite3_step(s)) == SQLITE_ROW) {
            printf("%s[", row++ ? "," : "");
            for (int i = 0; i < sqlite3_column_count(s); i++) {
                if (i) putchar(',');
                const unsigned char *p = sqlite3_column_text(s, i);
                if (!p) {
                    printf("null");
                    continue;
                }
                putchar('"');
                for (; *p; ++p) {
                    if (*p == '"' || *p == '\\') putchar('\\');
                    if (*p < ' ') printf("\\u%04x", (unsigned)*p);
                    else putchar(*p);
                }
                putchar('"');
            }
            putchar(']');
        }
    }
    sqlite3_finalize(s);
    printf("],\"rc\":%d,\"auto\":%d}\n", rc & 255, sqlite3_get_autocommit(db));
}

static void config(sqlite3 *db, int value) {
    int out = -7;
    int rc = sqlite3_db_config(db, SQLITE_DBCONFIG_LEGACY_ALTER_TABLE, value, &out);
    printf("{\"rc\":%d,\"legacy\":%d}\n", rc, out);
}

static void controls(sqlite3 *db, const char *path) {
    config(db, -1);
    report(db, "PRAGMA legacy_alter_table");
    config(db, 2);
    report(db, "PRAGMA legacy_alter_table");
    report(db, "SELECT * FROM pragma_legacy_alter_table");
    sqlite3 *other = open_db(path);
    config(other, -1);
    assert(sqlite3_close(other) == SQLITE_OK);
    sqlite3_stmt *s = prepare(db, "PRAGMA legacy_alter_table='no'");
    config(db, -9);
    assert(sqlite3_column_count(s) == 0);
    assert(sqlite3_finalize(s) == SQLITE_OK);
    config(db, 0);
    execute(db, "BEGIN; PRAGMA legacy_alter_table=YES; ROLLBACK");
    config(db, -1);
    int rc = sqlite3_db_config(db, SQLITE_DBCONFIG_LEGACY_ALTER_TABLE, 0, (int *)0);
    printf("{\"null_output\":%d}\n", rc);
    config(db, -1);
    execute(db, "PRAGMA legacy_alter_table=ON");
    config(db, -1);
}

static void inspect(sqlite3 *db) {
    report(db, "SELECT type,name,tbl_name,sql FROM sqlite_schema ORDER BY type,name");
    report(db, "PRAGMA foreign_key_list(child)");
    report(db, "SELECT * FROM names ORDER BY v");
    report(db, "SELECT v FROM renamed INDEXED BY partial WHERE v IS NOT NULL ORDER BY v");
    report(db, "INSERT INTO renamed VALUES(2,'b')");
    report(db, "SELECT v FROM log ORDER BY v");
}

static void edges(sqlite3 *db, const char *mode) {
    int legacy = strstr(mode, "modern") == NULL;
    execute(db, legacy ? "PRAGMA legacy_alter_table=ON" : "PRAGMA legacy_alter_table=OFF");
    if (strstr(mode, "check")) {
        execute(db, "CREATE TABLE t(v INT CHECK(t.v>0)); INSERT INTO t VALUES(1)");
    } else if (strstr(mode, "partial")) {
        execute(db, "CREATE TABLE t(v INT); CREATE INDEX ix ON t(v) WHERE t.v>0;"
                    "INSERT INTO t VALUES(1)");
    } else if (strstr(mode, "names")) {
        execute(db, "CREATE TABLE t(v INT); CREATE TABLE log(v INT);"
                    "CREATE TRIGGER t AFTER INSERT ON t BEGIN INSERT INTO log VALUES(NEW.v); END");
    } else if (strstr(mode, "temp")) {
        execute(db, "CREATE TABLE t(v INT); CREATE TABLE log(v INT);"
                    "CREATE TEMP TRIGGER trig AFTER INSERT ON main.t BEGIN "
                    "INSERT INTO log SELECT v FROM t; END");
    } else if (strstr(mode, "self")) {
        execute(db, strstr(mode, "fkon") ? "PRAGMA foreign_keys=ON" : "PRAGMA foreign_keys=OFF");
        execute(db, "CREATE TABLE t(v INT PRIMARY KEY, parent INT, FOREIGN KEY(parent) REFERENCES t(v));"
                    "INSERT INTO t VALUES(1,NULL)");
    } else {
        assert(strstr(mode, "unrelated"));
        execute(db, "CREATE TABLE t(v INT); CREATE TABLE log(v INT);"
                    "CREATE TRIGGER broken AFTER DELETE ON log BEGIN DELETE FROM nope; END");
    }
    execute(db, "BEGIN; SAVEPOINT s");
    report(db, "ALTER TABLE t RENAME TO r");
    report(db, "SELECT type,name,tbl_name,sql FROM sqlite_schema ORDER BY type,name");
    report(db, "SELECT name,tbl_name,sql FROM sqlite_temp_schema ORDER BY name");
    report(db, "PRAGMA foreign_key_list(r)");
    report(db, "INSERT INTO r(v) VALUES(2)");
    report(db, "SELECT v FROM t WHERE v>0 ORDER BY v");
    report(db, "SELECT v FROM r WHERE v>0 ORDER BY v");
    report(db, "SELECT v FROM log ORDER BY v");
    execute(db, "ROLLBACK TO s; RELEASE s; COMMIT");
    report(db, "SELECT type,name,tbl_name,sql FROM sqlite_schema ORDER BY type,name");
    report(db, "SELECT name,tbl_name,sql FROM sqlite_temp_schema ORDER BY name");
    report(db, "SELECT v FROM t ORDER BY v");
}

static void expiry(sqlite3 *db) {
    sqlite3_stmt *s = prepare(db, "SELECT 1");
    config(db, 0);
    printf("{\"same\":%d}\n", sqlite3_expired(s));
    config(db, 1);
    printf("{\"changed\":%d}\n", sqlite3_expired(s));
    assert(sqlite3_step(s) == SQLITE_ROW);
    printf("{\"reprepare\":%d}\n", sqlite3_stmt_status(s, SQLITE_STMTSTATUS_REPREPARE, 0));
    assert(sqlite3_finalize(s) == SQLITE_OK);
    s = prepare(db, "PRAGMA legacy_alter_table");
    sqlite3_stmt *set = prepare(db, "PRAGMA legacy_alter_table=OFF");
    printf("{\"prepared\":%d}\n", sqlite3_expired(s));
    config(db, -1);
    assert(sqlite3_step(s) == SQLITE_ROW);
    printf("{\"prior\":%d}\n", sqlite3_column_int(s, 0));
    assert(sqlite3_finalize(s) == SQLITE_OK);
    s = prepare(db, "SELECT 1");
    assert(sqlite3_step(set) == SQLITE_DONE);
    printf("{\"stepped\":%d}\n", sqlite3_expired(s));
    assert(sqlite3_finalize(s) == SQLITE_OK);
    assert(sqlite3_finalize(set) == SQLITE_OK);
}

static void attach_aux(sqlite3 *db, const char *path) {
    sqlite3_stmt *attach = prepare(db, "ATTACH ? AS aux");
    assert(sqlite3_bind_text(attach, 1, path, -1, SQLITE_STATIC) == SQLITE_OK);
    assert(sqlite3_step(attach) == SQLITE_DONE);
    assert(sqlite3_finalize(attach) == SQLITE_OK);
}

static void check_temp(sqlite3 *db) {
    report(db, "SELECT name,tbl_name,sql FROM sqlite_temp_schema ORDER BY name");
    report(db, "SELECT * FROM tm ORDER BY k");
    report(db, "SELECT * FROM ta ORDER BY k");
    report(db, "SELECT * FROM tt ORDER BY k");
    report(db, "SELECT * FROM log ORDER BY k");
}

/* The target of a TEMP trigger and the tables in its body resolve separately. */
static void temp_rename(sqlite3 *db, const char *mode, const char *path) {
    int aux = strstr(mode, "aux") != NULL;
    int shadow = strstr(mode, "shadow") != NULL;
    attach_aux(db, path);
    execute(db, "CREATE TABLE main.t(k TEXT); INSERT INTO main.t VALUES('original-main');"
                "CREATE TABLE aux.t(k TEXT); INSERT INTO aux.t VALUES('original-aux')");
    if (shadow) {
        execute(db, "CREATE TEMP TABLE t(k TEXT); INSERT INTO temp.t VALUES('original-temp')");
    }
    execute(db, "CREATE TEMP VIEW tm AS SELECT k FROM main.t;"
                "CREATE TEMP VIEW ta AS SELECT k FROM aux.t;"
                "CREATE TEMP VIEW tt AS SELECT k FROM t;"
                "CREATE TEMP TABLE log(k TEXT);"
                "CREATE TEMP TRIGGER trig_m AFTER INSERT ON main.t BEGIN "
                "INSERT INTO log SELECT k FROM t; END;"
                "CREATE TEMP TRIGGER trig_a AFTER INSERT ON aux.t BEGIN "
                "INSERT INTO log SELECT k FROM t; END;"
                "CREATE TEMP TRIGGER trig_t AFTER INSERT ON t BEGIN "
                "INSERT INTO log SELECT k FROM t; END;"
                "CREATE TEMP TRIGGER qualified AFTER INSERT ON main.t BEGIN "
                "INSERT INTO log SELECT k FROM aux.t; END");
    execute(db, strstr(mode, "legacy") ? "PRAGMA legacy_alter_table=ON" :
                                        "PRAGMA legacy_alter_table=OFF");
    execute(db, "BEGIN; SAVEPOINT s");
    report(db, aux ? "ALTER TABLE aux.t RENAME TO r" : "ALTER TABLE main.t RENAME TO r");
    report(db, aux ? "INSERT INTO main.t VALUES('new-main')" : "INSERT INTO main.r VALUES('new-main')");
    report(db, aux ? "INSERT INTO aux.r VALUES('new-aux')" : "INSERT INTO aux.t VALUES('new-aux')");
    if (shadow) report(db, "INSERT INTO temp.t VALUES('new-temp')");
    check_temp(db);
    execute(db, "ROLLBACK TO s; RELEASE s; COMMIT");
    report(db, "INSERT INTO main.t VALUES('after-undo')");
    check_temp(db);
}

static void rename_temp_table(sqlite3 *db, const char *mode, const char *path) {
    attach_aux(db, path);
    execute(db, "CREATE TABLE main.t(k); INSERT INTO main.t VALUES('main');"
                "CREATE TABLE aux.t(k); INSERT INTO aux.t VALUES('aux');"
                "CREATE TABLE main.s(k); CREATE TEMP TABLE log(k)");
    if (strstr(mode, "early")) {
        execute(db, "CREATE TEMP TRIGGER early AFTER INSERT ON t BEGIN "
                    "INSERT INTO log VALUES(new.k); END");
    }
    execute(db, "CREATE TEMP TABLE t(k); INSERT INTO temp.t VALUES('temp');"
                "CREATE TEMP VIEW tm AS SELECT k FROM main.t;"
                "CREATE TEMP VIEW ta AS SELECT k FROM aux.t;"
                "CREATE TEMP VIEW tt AS SELECT k FROM t;"
                "CREATE TEMP TRIGGER scan AFTER INSERT ON main.s BEGIN "
                "INSERT INTO log SELECT k FROM main.t;"
                "INSERT INTO log SELECT k FROM aux.t;"
                "INSERT INTO log SELECT k FROM t; END");
    if (strstr(mode, "main")) {
        execute(db, "CREATE TEMP TRIGGER tr AFTER INSERT ON main.t BEGIN "
                    "INSERT INTO log VALUES(new.k); END");
    } else if (strstr(mode, "aux")) {
        execute(db, "CREATE TEMP TRIGGER tr AFTER INSERT ON aux.t BEGIN "
                    "INSERT INTO log VALUES(new.k); END");
    } else if (!strstr(mode, "early")) {
        execute(db, "CREATE TEMP TRIGGER tr AFTER INSERT ON temp.t BEGIN "
                    "INSERT INTO log VALUES(new.k); END");
    }
    execute(db, strstr(mode, "legacy") ? "PRAGMA legacy_alter_table=ON" :
                                        "PRAGMA legacy_alter_table=OFF");
    execute(db, "BEGIN; INSERT INTO log VALUES('prior'); SAVEPOINT s");
    report(db, "ALTER TABLE temp.t RENAME TO r");
    report(db, "INSERT INTO main.t VALUES('new-main')");
    report(db, "INSERT INTO aux.t VALUES('new-aux')");
    report(db, "INSERT INTO temp.r VALUES('new-temp')");
    report(db, "INSERT INTO main.s VALUES(1)");
    check_temp(db);
    execute(db, "ROLLBACK TO s; RELEASE s; COMMIT");
    report(db, "INSERT INTO temp.t VALUES('after-undo')");
    check_temp(db);
}

int main(int argc, char **argv) {
    assert(argc == 4);
    const char *mode = argv[1];
    sqlite3 *db = open_db(argv[2]);
    if (!strncmp(mode, "target-", 7)) {
        rename_temp_table(db, mode, argv[3]);
    } else if (!strncmp(mode, "temp-", 5)) {
        temp_rename(db, mode, argv[3]);
    } else if (!strcmp(mode, "controls")) {
        controls(db, argv[2]);
    } else if (!strcmp(mode, "expiry")) {
        expiry(db);
    } else if (!strncmp(mode, "edge-", 5)) {
        edges(db, mode);
    } else {
        int legacy = strstr(mode, "modern") == NULL;
        int fk = strstr(mode, "fkon") != NULL;
        execute(db, fk ? "PRAGMA foreign_keys=ON" : "PRAGMA foreign_keys=OFF");
        execute(db,
            "CREATE TABLE t(id INTEGER PRIMARY KEY, v TEXT UNIQUE);"
            "CREATE TABLE child(x INT REFERENCES t(id));"
            "CREATE TABLE log(v TEXT);"
            "CREATE INDEX partial ON t(v) WHERE v IS NOT NULL;"
            "CREATE VIEW names AS SELECT v FROM t;"
            "CREATE TRIGGER own AFTER INSERT ON t BEGIN INSERT INTO log SELECT v FROM t WHERE id=new.id; END;"
            "CREATE TRIGGER foreign_body AFTER INSERT ON log BEGIN UPDATE t SET v=NEW.v WHERE id=-99; END;"
            "INSERT INTO t VALUES(1,'a')");
        execute(db, "BEGIN");
        sqlite3_stmt *rename = prepare(db, "ALTER TABLE t RENAME TO renamed");
        if (strstr(mode, "config")) config(db, legacy);
        else execute(db, legacy ? "PRAGMA legacy_alter_table=ON" : "PRAGMA legacy_alter_table=OFF");
        int rc = sqlite3_step(rename);
        printf("{\"rename\":%d}\n", rc);
        sqlite3_finalize(rename);
        execute(db, "SAVEPOINT probe");
        inspect(db);
        execute(db, "ROLLBACK TO probe; RELEASE probe");
        execute(db, strstr(mode, "abort") ? "ROLLBACK" : "COMMIT");
        execute(db, "SAVEPOINT live");
        inspect(db);
        execute(db, "ROLLBACK TO live; RELEASE live");
        assert(sqlite3_close(db) == SQLITE_OK);
        db = open_db(argv[2]);
        config(db, -1);
        inspect(db);
    }
    assert(sqlite3_close(db) == SQLITE_OK);
    return 0;
}
