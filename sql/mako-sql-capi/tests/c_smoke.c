/* Standalone C consumer; the qualification runner starts its durable peer. */
#include "mako_sql.h"
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

int mako_sql_check_scalar_abi(sqlite3 *db);
int mako_sql_check_statement_lifecycle(sqlite3 *db);
int mako_sql_check_busy_cleanup(sqlite3 *owner, sqlite3 *blocked);
int mako_sql_check_failed_open(const char *name);
int mako_sql_check_function_ownership(const char *name);
int mako_sql_check_function_replacement(const char *name);
int mako_sql_check_function_overloads(const char *name);
int mako_sql_check_step_errors(const char *name);
int mako_sql_check_function_resolution(const char *name);
int mako_sql_check_function_determinism(const char *name, const char *suite);
int mako_sql_check_function_access(const char *name, const char *suite);
int mako_sql_check_projection(const char *name, const char *suite);
int mako_sql_check_aggregate(const char *name, const char *suite);
int mako_sql_check_window(const char *name, const char *suite);
int mako_sql_check_aggregate_ownership(const char *name);
int mako_sql_check_aggregate_replacement(const char *name);
int mako_sql_check_aggregate_registration(const char *name);
int mako_sql_check_aggregate_values(const char *name);
int mako_sql_check_aggregate_allocation(const char *name);

static void check(int code, mako_sql_error *error) {
    if (code == SQLITE_OK) { assert(error == NULL); return; }
    fprintf(stderr, "Mako result %d: %s\n", code, mako_sql_error_message(error));
    mako_sql_error_free(error);
    exit(1);
}
int main(int argc, char **argv) {
    assert(argc == 2 || argc == 3);
    FILE *file = fopen(argv[1], "rb");
    assert(file != NULL);
    assert(fseek(file, 0, SEEK_END) == 0);
    long length = ftell(file);
    assert(length >= 0 && length < 1024 * 1024);
    rewind(file);
    char *config = malloc((size_t)length + 1);
    assert(config != NULL);
    assert(fread(config, 1, (size_t)length, file) == (size_t)length);
    config[length] = 0;
    assert(fclose(file) == 0);
    mako_sql_runtime *runtime = NULL;
    mako_sql_catalog *catalog = NULL;
    mako_sql_error *error = NULL;
    int code = mako_sql_runtime_open(config, &runtime, &error);
    free(config);
    check(code, error);
    code = mako_sql_runtime_wait_ready(runtime, 30000, &error);
    check(code, error);
    const uint8_t namespace_id[16] = {0x71};
    code = mako_sql_catalog_register(runtime, "c-application", 1, namespace_id,
                                    &catalog, &error);
    check(code, error);
    code = mako_sql_catalog_initialize(catalog, &error);
    check(code, error);
    mako_sql_runtime_close(runtime);
    if (argc == 3) {
        if (!strncmp(argv[2], "window-", 7)) {
            assert(mako_sql_check_window("c-application", argv[2] + 7) == 0);
            puts("C application: window callbacks passed");
        } else if (!strncmp(argv[2], "aggregate-", 10)) {
            const char *suite = argv[2] + 10;
            if (!strcmp(suite, "ownership"))
                assert(mako_sql_check_aggregate_ownership("c-application") == 0);
            else if (!strcmp(suite, "replacement"))
                assert(mako_sql_check_aggregate_replacement("c-application") == 0);
            else if (!strcmp(suite, "registration"))
                assert(mako_sql_check_aggregate_registration("c-application") == 0);
            else if (!strcmp(suite, "allocation"))
                assert(mako_sql_check_aggregate_allocation("c-application") == 0);
            else if (!strcmp(suite, "values"))
                assert(mako_sql_check_aggregate_values("c-application") == 0);
            else
                assert(mako_sql_check_aggregate("c-application", suite) == 0);
            puts("C application: aggregate callbacks passed");
        } else if (!strncmp(argv[2], "projection-", 11)) {
            assert(mako_sql_check_projection("c-application", argv[2] + 11) == 0);
            puts("C application: projection evaluation passed");
        } else if (!strncmp(argv[2], "access-", 7)) {
            assert(mako_sql_check_function_access("c-application", argv[2] + 7) == 0);
            puts("C application: function access passed");
        } else {
            assert(mako_sql_check_function_determinism("c-application", argv[2]) == 0);
            puts("C application: function determinism passed");
        }
        mako_sql_catalog_unregister(catalog);
        return 0;
    }
    assert(mako_sql_check_failed_open("c-application-missing-catalog") == 0);
    assert(mako_sql_check_function_ownership("c-application") == 0);
    assert(mako_sql_check_function_replacement("c-application") == 0);
    assert(mako_sql_check_function_overloads("c-application") == 0);
    assert(mako_sql_check_step_errors("c-application") == 0);
    assert(mako_sql_check_function_resolution("c-application") == 0);
    sqlite3 *db = NULL;
    assert(sqlite3_open("c-application", &db) == SQLITE_OK);
    assert(mako_sql_check_scalar_abi(db) == 0);
    assert(mako_sql_check_statement_lifecycle(db) == 0);
    sqlite3 *blocked = NULL;
    assert(sqlite3_open("c-application", &blocked) == SQLITE_OK);
    assert(mako_sql_check_busy_cleanup(db, blocked) == 0);
    assert(sqlite3_close(blocked) == SQLITE_OK);
    assert(sqlite3_exec(db, "CREATE TABLE t(id INTEGER PRIMARY KEY,v TEXT);"
        "CREATE INDEX by_value ON t(v); INSERT INTO t VALUES(1,'a'),(2,'b');"
        "ALTER TABLE t ADD COLUMN n DEFAULT 7; BEGIN; DELETE FROM t; ROLLBACK;",
        NULL, NULL, NULL) == SQLITE_OK);
    sqlite3_stmt *statement = NULL;
    assert(sqlite3_prepare_v2(db, "SELECT id,n FROM t INDEXED BY by_value WHERE v>=? ORDER BY v",
                             -1, &statement, NULL) == SQLITE_OK);
    assert(sqlite3_bind_text(statement, 1, "a", -1, SQLITE_STATIC) == SQLITE_OK);
    assert(sqlite3_step(statement) == SQLITE_ROW);
    assert(sqlite3_column_int(statement, 0) == 1);
    assert(sqlite3_column_int(statement, 1) == 7);
    assert(sqlite3_close(db) == SQLITE_BUSY);
    assert(sqlite3_close_v2(db) == SQLITE_OK);
    mako_sql_catalog_unregister(catalog);
    assert(sqlite3_step(statement) == SQLITE_ROW);
    assert(sqlite3_column_int(statement, 0) == 2);
    assert(sqlite3_step(statement) == SQLITE_DONE);
    assert(sqlite3_finalize(statement) == SQLITE_OK);
    puts("C application: schema, index, rollback, bind and close_v2 ownership passed");
    return 0;
}
