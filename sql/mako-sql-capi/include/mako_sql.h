#ifndef MAKO_SQL_H
#define MAKO_SQL_H
#include <stdint.h>
#include "sqlite3.h"
#ifdef __cplusplus
extern "C" {
#endif

typedef struct mako_sql_runtime mako_sql_runtime;
typedef struct mako_sql_catalog mako_sql_catalog;
typedef struct mako_sql_error mako_sql_error;
typedef struct mako_sql_transaction_id {
    uint32_t coordinator;
    uint32_t worker;
    uint64_t incarnation;
    uint64_t attempt;
} mako_sql_transaction_id;

enum mako_sql_error_kind {
    MAKO_SQL_NO_STORAGE_ERROR = 0,
    MAKO_SQL_BUSY = 1, MAKO_SQL_TRY_AGAIN = 2,
    MAKO_SQL_INVALID_ARGUMENT = 3, MAKO_SQL_NOT_SUPPORTED = 4,
    MAKO_SQL_IO_ERROR = 5, MAKO_SQL_CORRUPTION = 6,
    MAKO_SQL_ABORTED = 7, MAKO_SQL_INCOMPLETE = 8,
    MAKO_SQL_UNKNOWN_COMMIT = 9, MAKO_SQL_COMMITTED_FAILURE = 10
};
enum mako_sql_outcome { MAKO_SQL_COMMIT = 1, MAKO_SQL_ABORT = 2 };

/* All returned status codes are SQLite result codes. Error outputs are optional;
 * each call first clears its error output. Free a previous error before reusing
 * that output slot. Input strings are NUL terminated and borrowed for the call.
 * Destroy each opaque handle once, after concurrent calls using it finish.
 * Runtime/catalog functions require a library built with the native feature. */
int mako_sql_runtime_open(const char *config_json, mako_sql_runtime **out,
                          mako_sql_error **error);
int mako_sql_runtime_wait_ready(const mako_sql_runtime *, uint64_t timeout_ms,
                                mako_sql_error **error);
void mako_sql_runtime_close(mako_sql_runtime *);

/* Register an exact name for one SQL-owned table and 16-byte namespace.
 * Registration does no catalog I/O. Initialize explicitly before first use.
 * Persistent opens use registered names, including decoded URI names.
 * Private memory and temporary databases use local execution storage.
 * Existing SQL handles remain valid after unregister/runtime_close.
 * Close any non-null diagnostic handle returned by a failed open. */
int mako_sql_catalog_register(const mako_sql_runtime *, const char *name,
                              uint64_t table, const uint8_t namespace_id[16],
                              mako_sql_catalog **out, mako_sql_error **error);
int mako_sql_catalog_initialize(const mako_sql_catalog *, mako_sql_error **error);
void mako_sql_catalog_unregister(mako_sql_catalog *);

/* Configure a UTF-8 SQL ATTACH name for future opens of catalog. Initialize the
 * target before use. Both catalogs must share one runtime; target may equal
 * catalog. Existing connections keep their original configuration. Repeating a
 * name for the same target succeeds; rebinding it to another target fails.
 * Call with exclusive access to catalog. Existing SQL handles may run concurrently.
 * This does no storage I/O and does not execute SQL ATTACH. */
int mako_sql_catalog_configure_attachment(mako_sql_catalog *catalog, const char *name,
                                          const mako_sql_catalog *target,
                                          mako_sql_error **error);


/* These functions return independently owned diagnostics. NOTFOUND means there
 * is no diagnostic. last_open_error transfers and clears the calling thread's
 * slot; retrieve it before that thread's next sqlite3_open call. storage_error
 * copies the diagnostic without altering the SQL handle, including failed-open
 * handles. Each copied diagnostic retains its original outcome authority. */
int mako_sql_last_open_error(mako_sql_error **out);
int mako_sql_storage_error(const sqlite3 *, mako_sql_error **out);
void mako_sql_error_free(mako_sql_error *);
const char *mako_sql_error_message(const mako_sql_error *);
int mako_sql_error_kind(const mako_sql_error *);
int mako_sql_error_transaction(const mako_sql_error *, mako_sql_transaction_id *out);

/* Only UNKNOWN_COMMIT may be resolved. Preserve its original ID and never
 * replay its SQL. The error retains the runtime even after all SQL handles close.
 * OK writes COMMIT or ABORT to outcome. Errors leave outcome unchanged.
 * Resolution does not reactivate a failed SQL connection. COMMITTED_FAILURE
 * already confirms Commit and must not be retried or resolved as uncertainty. */
int mako_sql_error_resolve(const mako_sql_error *, int *outcome, mako_sql_error **error);

#ifdef __cplusplus
}
#endif
#endif
