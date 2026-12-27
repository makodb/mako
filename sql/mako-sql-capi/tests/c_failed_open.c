/* Shared with the pinned SQLite oracle and the production Mako C consumer. */
#include "sqlite3.h"
#include <assert.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

int mako_sql_check_failed_open(const char *name) {
    int failures = 0;
    for (int mode = 0; mode < 3; ++mode) {
        sqlite3 *db = NULL;
        int code = mode == 0 ? sqlite3_open(name, &db) :
            sqlite3_open_v2(name, &db, mode == 1 ? SQLITE_OPEN_READONLY :
                           SQLITE_OPEN_READWRITE | SQLITE_OPEN_CREATE, NULL);
        int present = db != NULL;
        int diagnostic = db ? sqlite3_errcode(db) : -1;
        int extended = db ? sqlite3_extended_errcode(db) : -1;
        const char *message = sqlite3_errmsg(db);
        int useful = message && *message && strcmp(message, "out of memory") != 0;
        char *saved = malloc(strlen(message) + 1);
        assert(saved != NULL);
        strcpy(saved, message);
        sqlite3_stmt *statement = (sqlite3_stmt *)(uintptr_t)1;
        int prepare = db ? sqlite3_prepare_v2(db, "SELECT 1", -1, &statement, NULL) : -1;
        char sentinel[] = "untouched";
        char *execution_error = sentinel;
        int execute = db ? sqlite3_exec(db, "SELECT 1", NULL, NULL, &execution_error) : -1;
        int preserved = db && sqlite3_errcode(db) == diagnostic &&
            sqlite3_extended_errcode(db) == extended &&
            strcmp(sqlite3_errmsg(db), saved) == 0;
        free(saved);
        int close = mode == 1 ? sqlite3_close_v2(db) : sqlite3_close(db);
        int pass = code == SQLITE_CANTOPEN && present &&
            diagnostic == SQLITE_CANTOPEN && extended == SQLITE_CANTOPEN && useful &&
            prepare == SQLITE_MISUSE && statement == NULL && execute == SQLITE_MISUSE &&
            execution_error == sentinel && preserved && close == SQLITE_OK;
        failures += !pass;
        printf("{\"mode\":%d,\"code\":%d,\"handle\":%d,\"diagnostic\":%d,\"extended\":%d,"
               "\"useful_message\":%d,\"prepare\":%d,\"statement_null\":%d,\"execute\":%d,"
               "\"execution_error_untouched\":%d,\"diagnostics_preserved\":%d,\"close\":%d,\"pass\":%d}\n",
               mode, code, present, diagnostic, extended, useful, prepare, statement == NULL,
               execute, execution_error == sentinel, preserved, close, pass);
        fflush(stdout);
    }
    return failures != 0;
}
