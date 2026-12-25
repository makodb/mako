/* Replay a reviewed generic database command. Never edit the caller's BSON. */
#include "driver.h"
#include <stdlib.h>
#include <string.h>

typedef struct {
    mongoc_database_t *database;
    const bson_t *body;
    const mongoc_read_prefs_t *preference;
    bson_t *replies;
    uint32_t calls;
} command_call_t;

static bool BSON_CALL
execute_body(mongoc_client_session_t *session, void *data, bson_t **failure, bson_error_t *error) {
    command_call_t *call = data;
    bson_t opts = BSON_INITIALIZER;
    if (session && !mongoc_client_session_append(session, &opts, error)) exit(2);
    bson_t reply;
    bool ok = mongoc_database_command_with_opts(call->database, call->body, call->preference, &opts, &reply, error);
    append_doc(call->replies, call->calls++, &reply);
    if (!ok && failure) *failure = bson_copy(&reply);
    bson_destroy(&reply);
    bson_destroy(&opts);
    return ok;
}

void invoke_generic(mongoc_client_t *client, const bson_t *req, bson_t *out) {
    bson_error_t error = {0};
    if (bson_has_field(req, "serverApi")) {
        mongoc_server_api_t *api = read_api_options(req);
        if (!mongoc_client_set_server_api(client, api, &error)) exit(2);
        mongoc_server_api_destroy(api);
    }
    mongoc_database_t *database = mongoc_client_get_database(client, text(req, "database"));
    if (bson_has_field(req, "readDefault")) {
        mongoc_read_concern_t *read = mongoc_read_concern_new();
        if (!mongoc_read_concern_set_level(read, text(req, "readDefault"))) exit(2);
        mongoc_database_set_read_concern(database, read);
        mongoc_read_concern_destroy(read);
    }
    if (bson_has_field(req, "writeDefault")) {
        bson_iter_t w;
        if (!bson_iter_init_find(&w, req, "writeDefault") || !BSON_ITER_HOLDS_INT32(&w)) exit(2);
        mongoc_write_concern_t *write = mongoc_write_concern_new();
        mongoc_write_concern_set_w(write, bson_iter_int32(&w));
        mongoc_database_set_write_concern(database, write);
        mongoc_write_concern_destroy(write);
    }
    mongoc_read_prefs_t *pref = NULL;
    if (bson_has_field(req, "mode")) {
        const char *mode = text(req, "mode");
        if (!strcmp(mode, "nearest")) pref = mongoc_read_prefs_new(MONGOC_READ_NEAREST);
        else if (!strcmp(mode, "primary")) pref = mongoc_read_prefs_new(MONGOC_READ_PRIMARY);
        else exit(2);
    }
    mongoc_client_session_t *session = NULL;
    if (bson_has_field(req, "session")) {
        session = mongoc_client_start_session(client, NULL, &error);
        if (!session) exit(2);
        BSON_APPEND_DOCUMENT(out, "explicit", mongoc_client_session_get_lsid(session));
    }

    bson_t input;
    subdoc(req, "command", &input);
    /* Use writable storage so an in-place edit is observable too. */
    bson_t *body = bson_copy(&input);
    bson_t replies = BSON_INITIALIZER;
    command_call_t call = {database, body, pref, &replies, 0};
    bool ok;
    if (bson_has_field(req, "transaction")) {
        mongoc_transaction_opt_t *opts = mongoc_transaction_opts_new();
        if (!session) exit(2);
        if (bson_has_field(req, "transactionRead")) {
            mongoc_read_concern_t *read = mongoc_read_concern_new();
            if (!mongoc_read_concern_set_level(read, text(req, "transactionRead"))) exit(2);
            mongoc_transaction_opts_set_read_concern(opts, read);
            mongoc_read_concern_destroy(read);
        }
        bson_t reply;
        ok = mongoc_client_session_with_transaction(session, execute_body, opts, &call, &reply, &error);
        BSON_APPEND_DOCUMENT(out, "transactionReply", &reply);
        bson_destroy(&reply);
        mongoc_transaction_opts_destroy(opts);
    } else {
        ok = execute_body(session, &call, NULL, &error);
        if (ok && bson_has_field(req, "repeat")) {
            BSON_APPEND_BOOL(out, "firstUnchanged", bson_equal(&input, body));
            ok = execute_body(session, &call, NULL, &error);
        }
    }
    BSON_APPEND_BOOL(out, "success", ok);
    BSON_APPEND_BOOL(out, "unchanged", bson_equal(&input, body));
    BSON_APPEND_ARRAY(out, "replies", &replies);
    if (!ok) {
        BSON_APPEND_BOOL(out, "socket", error.domain == MONGOC_ERROR_STREAM && error.code == MONGOC_ERROR_STREAM_SOCKET);
    }
    bson_destroy(&replies);
    bson_destroy(body);
    bson_destroy(&input);
    if (session) mongoc_client_session_destroy(session);
    if (pref) mongoc_read_prefs_destroy(pref);
    mongoc_database_destroy(database);
}
