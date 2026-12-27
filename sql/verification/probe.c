// Diagnostic comparison for the implementation boundaries in README.md.
// Build once with the reference library and once with the KV model fixture.
#include <sqlite3.h>
#include <stdio.h>
#include <string.h>

#ifdef MAKO_MODEL
extern int mako_fixture_model_register(const char *, const unsigned char *);
extern int mako_fixture_model_close(void);
#endif

static int allow(void *data, int code, const char *a, const char *b,
                 const char *schema, const char *source) {
    (void)data;
    (void)code;
    (void)a;
    (void)b;
    (void)schema;
    (void)source;
    return SQLITE_OK;
}

int main(void) {
#ifdef MAKO_MODEL
    const char *name = "sql-proof-probe";
    if (mako_fixture_model_register(name, (const unsigned char *)"0123456789abcdef"))
        return 1;
#else
    const char *name = ":memory:";
#endif
    sqlite3 *db = NULL;
    if (sqlite3_open(name, &db) != SQLITE_OK)
        return 1;
    int auth = sqlite3_set_authorizer(db, allow, NULL);
    char **cells = NULL;
    int rows = 0, cols = 0;
    int rc = sqlite3_get_table(db, "SELECT NULL AS a, 'NULL' AS b", &cells, &rows, &cols, NULL);
    if (rc != SQLITE_OK || !cells || rows != 1 || cols != 2 || !cells[3] || strcmp(cells[3], "NULL"))
        return 1;
    printf("authorizer=%d sql_null=%s text_null=%s\n", auth,
           cells[2] ? cells[2] : "<null pointer>", cells[3]);
    int conforms = auth == SQLITE_OK && cells[2] == NULL;
    sqlite3_free_table(cells);
    if (sqlite3_close(db) != SQLITE_OK)
        return 1;
#ifdef MAKO_MODEL
    if (mako_fixture_model_close())
        return 1;
#endif
    return conforms ? 0 : 2;
}
