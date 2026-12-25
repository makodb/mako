/* A bounded user program. Labels here are supplied by the callback. */
#include "driver.h"
#include <stdlib.h>
#include <string.h>

/* Only the paired timing program uses this test hook from the pinned
 * release's test-mongoc-with-transaction.c. Each invocation has its own
 * process and the callback and jitter source execute on the caller. */
#define MONGOC_COMPILATION
#include <mongoc/mongoc-client-session-private.h>
#undef MONGOC_COMPILATION
static _Thread_local int32_t jitter;
static _Thread_local int32_t draws;

static double fixed_jitter(mongoc_jitter_source_t *source) {
    (void)source;
    draws++;
    return jitter;
}

typedef struct {
    mongoc_client_session_t *session;
    mongoc_collection_t *collection;
    bson_iter_t actions;
    int32_t count;
    bool matches;
    bool empty_document;
    bson_t *insert_output;
} program_t;

enum { APPLICATION = 65535, STOP = 1 };

static bool BSON_CALL body(mongoc_client_session_t *session, void *data, bson_t **reply, bson_error_t *error) {
    program_t *program = data;
    program->count++;
    program->matches &= session == program->session && mongoc_client_session_in_transaction(session);
    if (!bson_iter_next(&program->actions) || !BSON_ITER_HOLDS_UTF8(&program->actions)) {
        bson_set_error(error, APPLICATION, STOP, "exhausted callback actions");
        return false;
    }
    const char *action = bson_iter_utf8(&program->actions, NULL);
    bson_t doc = BSON_INITIALIZER;
    bson_t opts = BSON_INITIALIZER;
    bson_t result;
    if (!program->empty_document) {
        BSON_APPEND_INT32(&doc, "_id", program->count);
    }
    if (!mongoc_client_session_append(session, &opts, error)) {
        bson_destroy(&doc);
        bson_destroy(&opts);
        return false;
    }
    bool ok = mongoc_collection_insert_one(program->collection, &doc, &opts, &result, error);
    if (program->insert_output && program->count == 1) {
        BSON_APPEND_DOCUMENT(program->insert_output, "insertReply", &result);
    }
    bson_destroy(&opts);
    bson_destroy(&doc);
    if (!ok) {
        *reply = bson_copy(&result);
        bson_destroy(&result);
        return false;
    }
    bson_destroy(&result);
    if (!strcmp(action, "return")) {
        return true;
    }
    if (!strcmp(action, "abort")) {
        return mongoc_client_session_abort_transaction(session, error);
    }
    if (!strcmp(action, "commit") || !strcmp(action, "uncertain")) {
        ok = mongoc_client_session_commit_transaction(session, &result, error);
        if (!ok || !strcmp(action, "commit")) {
            *reply = bson_copy(&result);
            bson_destroy(&result);
            return ok;
        }
        bson_destroy(&result);
    }
    *reply = bson_new();
    BSON_APPEND_INT32(*reply, "rejected", program->count);
    if (!strcmp(action, "retry") || !strcmp(action, "uncertain")) {
        bson_t labels = BSON_INITIALIZER;
        BSON_APPEND_UTF8(&labels, "0", !strcmp(action, "retry") ? "TransientTransactionError" :
                                                                  "UnknownTransactionCommitResult");
        BSON_APPEND_ARRAY(*reply, "errorLabels", &labels);
        bson_destroy(&labels);
    } else if (strcmp(action, "reject")) {
        exit(2);
    }
    bson_set_error(error, APPLICATION, STOP, "callback requested failure");
    return false;
}

void invoke_callback(mongoc_client_session_t *session, const mongoc_transaction_opt_t *opts,
                     const bson_t *request, bson_t *out) {
    program_t program = {.session = session, .matches = true,
                         .insert_output = bson_has_field(request, "inspectInsert") ? out : NULL};
    bson_iter_t it;
    if (!bson_iter_init_find(&it, request, "actions") || !BSON_ITER_HOLDS_ARRAY(&it) ||
        !bson_iter_recurse(&it, &program.actions)) {
        exit(2);
    }
    program.collection = mongoc_client_get_collection(mongoc_client_session_get_client(session),
                                                      "contract", text(request, "collection"));
    bson_t reply;
    bson_error_t error = {0};
    if (bson_iter_init_find(&it, request, "sessionJitter")) {
        if (!BSON_ITER_HOLDS_INT32(&it)) exit(2);
        jitter = bson_iter_int32(&it);
        if (jitter != 0 && jitter != 1) exit(2);
        draws = 0;
        program.empty_document = true;
        _mongoc_client_session_set_jitter_source(session, _mongoc_jitter_source_new(fixed_jitter));
    }
    const bool shortened = bson_has_field(request, "shortTransactionLimit");
    if (shortened) {
        if (program.empty_document || session->with_txn_timeout_ms != 0) exit(2);
        session->with_txn_timeout_ms = 10; /* Same fixture as the C driver's timeout tests. */
    }
    int64_t start = program.empty_document || shortened ? bson_get_monotonic_time() : 0;
    bool ok = mongoc_client_session_with_transaction(session, body, opts, &program, &reply, &error);
    if (shortened) {
        BSON_APPEND_INT64(out, "elapsedMS", (bson_get_monotonic_time() - start) / 1000);
        BSON_APPEND_INT64(out, "limitMS", session->with_txn_timeout_ms);
        session->with_txn_timeout_ms = 0;
    }
    if (program.empty_document) {
        BSON_APPEND_INT64(out, "elapsedMicros", bson_get_monotonic_time() - start);
        BSON_APPEND_INT32(out, "draws", draws);
    }
    BSON_APPEND_INT32(out, "attempts", program.count);
    BSON_APPEND_BOOL(out, "sessionMatches", program.matches);
    BSON_APPEND_BOOL(out, "success", ok);
    BSON_APPEND_DOCUMENT(out, "reply", &reply);
    if (!ok) {
        bson_t issue = BSON_INITIALIZER;
        BSON_APPEND_BOOL(&issue, "application", error.domain == APPLICATION && error.code == STOP);
        BSON_APPEND_BOOL(&issue, "invalidState", error.domain == MONGOC_ERROR_TRANSACTION &&
                         error.code == MONGOC_ERROR_TRANSACTION_INVALID_STATE);
        BSON_APPEND_UTF8(&issue, "message", error.message);
        BSON_APPEND_INT32(&issue, "code", (int32_t) error.code);
        BSON_APPEND_DOCUMENT(out, "error", &issue);
        bson_destroy(&issue);
    }
    bson_destroy(&reply);
    mongoc_collection_destroy(program.collection);
}
