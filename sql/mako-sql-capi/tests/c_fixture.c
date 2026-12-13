/* Run an unchanged frontend C fixture against registered Mako catalogs.
 * The native runner supplies a runtime; FIXTURE_MODEL uses the shared KV model. */
#include "mako_sql.h"
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/resource.h>

static char names[64][32];
static unsigned catalog_count;

#ifdef FIXTURE_MODEL
int mako_fixture_model_register(const char *, const uint8_t *);
int mako_fixture_model_close(void);
#else
static mako_sql_runtime *runtime;
static mako_sql_catalog *catalogs[64];
static void check_at(int rc, mako_sql_error *error,
                     const char *function, int line) {
    if (rc == SQLITE_OK) { assert(error == NULL); return; }
    fprintf(stderr, "Mako result %d in %s:%d (storage kind %d): %s\n",
            rc, function, line, mako_sql_error_kind(error),
            mako_sql_error_message(error));
    mako_sql_transaction_id id = {0};
    if (mako_sql_error_transaction(error, &id) == SQLITE_OK) {
        fprintf(stderr, "Mako transaction %u:%u:%llu:%llu\n",
                id.coordinator, id.worker, (unsigned long long)id.incarnation,
                (unsigned long long)id.attempt);
    }
    mako_sql_error_free(error);
    exit(1);
}
#define check(rc, error) check_at((rc), (error), __func__, __LINE__)
#endif
static const char *new_named_catalog(const char *name) {
    unsigned id = catalog_count;
    assert(id < sizeof(names) / sizeof(names[0]));
    int length = name ? snprintf(names[id], sizeof(names[id]), "%s", name)
                      : snprintf(names[id], sizeof(names[id]), "fixture-%u", id);
    assert(length > 0 && (size_t)length < sizeof(names[id]));
    uint8_t namespace_id[16] = {0x72, (uint8_t)id};
#ifdef FIXTURE_MODEL
    assert(mako_fixture_model_register(names[id], namespace_id) == SQLITE_OK);
    catalog_count++;
#else
    mako_sql_error *error = NULL;
    int rc = mako_sql_catalog_register(runtime, names[id], 1, namespace_id,
                                       &catalogs[id], &error);
    check(rc, error);
    rc = mako_sql_catalog_initialize(catalogs[id], &error);
    check(rc, error);
    catalog_count++;
    for (unsigned i = 0; i < id; i++) {
        rc = mako_sql_catalog_configure_attachment(catalogs[id], names[i], catalogs[i], &error);
        check(rc, error);
        rc = mako_sql_catalog_configure_attachment(catalogs[i], names[id], catalogs[id], &error);
        check(rc, error);
    }
#endif
    return names[id];
}

static const char *new_catalog(void) {
    return new_named_catalog(NULL);
}

/* Separate :memory: opens must remain separate databases. Only explicit open
 * calls are redirected. SQL TEMP and ATTACH ':memory:' keep their own semantics. */
static int open_result(int rc, sqlite3 **out) {
    if (rc != SQLITE_OK) {
        sqlite3 *db = out ? *out : NULL;
        fprintf(stderr, "SQLite open rc=%d extended=%d: %s\n", rc,
                db ? sqlite3_extended_errcode(db) : rc,
                db ? sqlite3_errmsg(db) : "no diagnostic handle");
#ifndef FIXTURE_MODEL
        mako_sql_error *error = NULL;
        if (db && mako_sql_storage_error(db, &error) == SQLITE_OK) {
            fprintf(stderr, "Open storage kind %d: %s\n",
                    mako_sql_error_kind(error), mako_sql_error_message(error));
            mako_sql_transaction_id id = {0};
            if (mako_sql_error_transaction(error, &id) == SQLITE_OK) {
                fprintf(stderr, "Open transaction %u:%u:%llu:%llu\n",
                        id.coordinator, id.worker, (unsigned long long)id.incarnation,
                        (unsigned long long)id.attempt);
            }
            mako_sql_error_free(error);
        }
#endif
    }
    return rc;
}
int mako_fixture_open(const char *name, sqlite3 **out) {
    return open_result(sqlite3_open(!strcmp(name, ":memory:") ? new_catalog() : name, out), out);
}
int mako_fixture_open_v2(const char *name, sqlite3 **out, int flags, const char *vfs) {
    return open_result(sqlite3_open_v2(!strcmp(name, ":memory:") ? new_catalog() : name,
                                      out, flags, vfs), out);
}
#ifdef FIXTURE_VOID
int fixture_main(void);
#else
int fixture_main(int, char **);
#endif

int main(int argc, char **argv) {
    assert(argc == 3);
    struct rlimit no_core = {0, 0};
    assert(setrlimit(RLIMIT_CORE, &no_core) == 0);
    setvbuf(stdout, NULL, _IONBF, 0);
#ifdef FIXTURE_MODEL
    (void)argv;
    int rc = SQLITE_OK;
#else
    FILE *file = fopen(argv[1], "rb");
    assert(file != NULL);
    assert(fseek(file, 0, SEEK_END) == 0);
    long size = ftell(file);
    assert(size >= 0 && size < 1024 * 1024);
    rewind(file);
    char *config = malloc((size_t)size + 1);
    assert(config != NULL);
    assert(fread(config, 1, (size_t)size, file) == (size_t)size);
    config[size] = 0;
    assert(fclose(file) == 0);
    mako_sql_error *error = NULL;
    int rc = mako_sql_runtime_open(config, &runtime, &error);
    free(config);
    check(rc, error);
    rc = mako_sql_runtime_wait_ready(runtime, 30000, &error);
    check(rc, error);
#endif
#ifdef FIXTURE_VOID
    rc = fixture_main();
#else
    char *args[] = {argv[0], argv[2], NULL, NULL, NULL};
#if FIXTURE_PATHS > 0
    args[2] = (char *)new_catalog();
#ifdef FIXTURE_AUX_SUFFIX
    /* Some unchanged fixtures derive an attachment path from argv[2].
     * Register that exact name before opening the main connection. */
    char auxiliary[sizeof(names[0])];
    int length = snprintf(auxiliary, sizeof(auxiliary), "%s%s",
                          args[2], FIXTURE_AUX_SUFFIX);
    assert(length > 0 && (size_t)length < sizeof(auxiliary));
    new_named_catalog(auxiliary);
#endif
#endif
#if FIXTURE_PATHS > 1
    args[3] = (char *)new_catalog();
#endif
    rc = fixture_main(2 + FIXTURE_PATHS, args);
#endif
#ifdef FIXTURE_MODEL
    if (mako_fixture_model_close() != SQLITE_OK) return EXIT_FAILURE;
#else
    while (catalog_count) mako_sql_catalog_unregister(catalogs[--catalog_count]);
    mako_sql_runtime_close(runtime);
#endif
    return rc;
}
