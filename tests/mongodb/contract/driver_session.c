/* Exercise public session APIs and retain the handle for this client only. */
#include "driver.h"
#include <stdlib.h>
#include <string.h>

/* A single URI is edited between two client constructions. Transfer
 * only the BSON session option, never a session handle or connection. */
typedef struct {
    int32_t calls;
    int32_t with_session;
} identity_log;

static void identity_started(const mongoc_apm_command_started_t *event) {
    if (strcmp(mongoc_apm_command_started_get_command_name(event), "connectionStatus")) return;
    identity_log *log = mongoc_apm_command_started_get_context(event);
    ++log->calls;
    if (bson_has_field(mongoc_apm_command_started_get_command(event), "lsid")) ++log->with_session;
}

static mongoc_client_t *identity_client(const mongoc_uri_t *uri, identity_log *log) {
    bson_error_t error = {0};
    mongoc_client_t *client = mongoc_client_new_from_uri_with_error(uri, &error);
    if (!client) exit(2);
    mongoc_apm_callbacks_t *events = mongoc_apm_callbacks_new();
    mongoc_apm_set_command_started_cb(events, identity_started);
    if (!mongoc_client_set_apm_callbacks(client, events, log)) exit(2);
    mongoc_apm_callbacks_destroy(events);
    return client;
}

static void identity_status(mongoc_client_t *client, const bson_t *command, const bson_t *opts,
                            bson_t *rows, uint32_t index) {
    bson_t reply, auth, users;
    bson_error_t error = {0};
    if (!mongoc_client_command_with_opts(client, "admin", command, NULL, opts, &reply, &error)) exit(2);
    subdoc(&reply, "authInfo", &auth);
    subdoc(&auth, "authenticatedUsers", &users);
    char buffer[16];
    const char *key;
    bson_uint32_to_string(index, &key, buffer, sizeof buffer);
    BSON_APPEND_ARRAY(rows, key, &users);
    bson_destroy(&users);
    bson_destroy(&auth);
    bson_destroy(&reply);
}

void observe_identities(const char *base, const bson_t *req, bson_t *out) {
    bson_error_t error = {0};
    identity_log log = {0};
    mongoc_uri_t *uri = account_uri(base, req);
    if (!uri) exit(2);
    bson_t command = BSON_INITIALIZER, users = BSON_INITIALIZER, owners = BSON_INITIALIZER;
    bson_t first = BSON_INITIALIZER, second = BSON_INITIALIZER;
    BSON_APPEND_INT32(&command, "connectionStatus", 1);
    mongoc_client_t *a = identity_client(uri, &log);
    uint32_t index = 0;
    bson_iter_t it;
    if (!bson_iter_init_find(&it, req, "connected") || !BSON_ITER_HOLDS_BOOL(&it)) exit(2);
    if (bson_iter_bool(&it)) identity_status(a, &command, NULL, &users, index++);
    if (!mongoc_uri_set_username(uri, text(req, "secondUser")) ||
        !mongoc_uri_set_password(uri, text(req, "secondPassword"))) exit(2);
    mongoc_client_t *b = identity_client(uri, &log);
    mongoc_uri_destroy(uri);
    BSON_APPEND_UTF8(&owners, "0", mongoc_uri_get_username(mongoc_client_get_uri(a)));
    BSON_APPEND_UTF8(&owners, "1", mongoc_uri_get_username(mongoc_client_get_uri(b)));
    mongoc_client_session_t *sa = mongoc_client_start_session(a, NULL, &error);
    if (!sa || !mongoc_client_session_append(sa, &first, &error)) exit(2);
    identity_status(a, &command, &first, &users, index++);
    identity_status(b, &command, NULL, &users, index++);
    const int32_t before = log.calls;
    bson_t reply;
    bool accepted = mongoc_client_command_with_opts(b, "admin", &command, NULL, &first, &reply, &error);
    BSON_APPEND_BOOL(out, "invalidSession", !accepted && error.domain == MONGOC_ERROR_COMMAND &&
                                                   error.code == MONGOC_ERROR_COMMAND_INVALID_ARG);
    BSON_APPEND_INT32(out, "foreignCalls", log.calls - before);
    bson_destroy(&reply);
    identity_status(a, &command, NULL, &users, index++);
    mongoc_client_session_t *sb = mongoc_client_start_session(b, NULL, &error);
    if (!sb || !mongoc_client_session_append(sb, &second, &error)) exit(2);
    identity_status(b, &command, &second, &users, index);
    BSON_APPEND_ARRAY(out, "users", &users);
    BSON_APPEND_ARRAY(out, "uriOwners", &owners);
    BSON_APPEND_INT32(out, "calls", log.calls);
    BSON_APPEND_INT32(out, "sessionCalls", log.with_session);
    mongoc_client_session_destroy(sb);
    mongoc_client_session_destroy(sa);
    mongoc_client_destroy(b);
    mongoc_client_destroy(a);
    bson_destroy(&command);
    bson_destroy(&owners);
    bson_destroy(&users);
    bson_destroy(&first);
    bson_destroy(&second);
}

/* One public operation per worker. The pool lends a client to exactly
 * one thread at a time. No client handle crosses a return to the pool. */
bool checkout_operation(mongoc_client_t *client, const char *name, unsigned index) {
    mongoc_collection_t *coll = mongoc_client_get_collection(client, "contract", name);
    bson_t empty = BSON_INITIALIZER, value = BSON_INITIALIZER, update = BSON_INITIALIZER;
    BSON_APPEND_INT32(&value, "a", 1);
    BSON_APPEND_DOCUMENT(&update, "$set", &value);
    bson_error_t error = {0};
    bool ok;
    switch (index) {
    case 0:
        ok = mongoc_collection_insert_one(coll, &empty, NULL, NULL, &error);
        break;
    case 1:
        ok = mongoc_collection_delete_one(coll, &empty, NULL, NULL, &error);
        break;
    case 2:
        ok = mongoc_collection_update_one(coll, &empty, &update, NULL, NULL, &error);
        break;
    case 3: {
        mongoc_bulk_operation_t *bulk = mongoc_collection_create_bulk_operation_with_opts(coll, NULL);
        ok = mongoc_bulk_operation_update_one_with_opts(bulk, &empty, &update, NULL, &error) &&
             mongoc_bulk_operation_execute(bulk, NULL, &error) != 0;
        mongoc_bulk_operation_destroy(bulk);
        break;
    }
    case 4:
    case 5:
    case 6: {
        mongoc_find_and_modify_opts_t *opts = mongoc_find_and_modify_opts_new();
        ok = index == 4 ? mongoc_find_and_modify_opts_set_flags(opts, MONGOC_FIND_AND_MODIFY_REMOVE)
                        : mongoc_find_and_modify_opts_set_update(opts, index == 5 ? &update : &value);
        ok = ok && mongoc_collection_find_and_modify_with_opts(coll, &empty, opts, NULL, &error);
        mongoc_find_and_modify_opts_destroy(opts);
        break;
    }
    case 7: {
        mongoc_cursor_t *cursor = mongoc_collection_find_with_opts(coll, &empty, NULL, NULL);
        const bson_t *row;
        while (mongoc_cursor_next(cursor, &row)) {}
        ok = !mongoc_cursor_error(cursor, &error);
        mongoc_cursor_destroy(cursor);
        break;
    }
    default:
        exit(2);
    }
    bson_destroy(&update);
    bson_destroy(&value);
    bson_destroy(&empty);
    mongoc_collection_destroy(coll);
    return ok;
}

static mongoc_session_opt_t *options(const bson_t *req) {
    mongoc_session_opt_t *opts = mongoc_session_opts_new();
    bson_iter_t it;
    if (bson_iter_init_find(&it, req, "causalConsistency")) {
        mongoc_session_opts_set_causal_consistency(opts, bson_iter_bool(&it));
    }
    if (bson_iter_init_find(&it, req, "snapshot")) {
        mongoc_session_opts_set_snapshot(opts, bson_iter_bool(&it));
    }
    if (bson_iter_init_find(&it, req, "snapshotTime")) {
        uint32_t seconds, increment;
        if (!BSON_ITER_HOLDS_TIMESTAMP(&it)) exit(2);
        bson_iter_timestamp(&it, &seconds, &increment);
        mongoc_session_opts_set_snapshot_time(opts, seconds, increment);
    }
    return opts;
}

static mongoc_client_session_t *start(mongoc_client_t *client, settings_slot_t slots[2],
                                      const bson_t *req, bson_t *output) {
    bool stored = bson_has_field(req, "sessionSlot");
    mongoc_session_opt_t *opts = stored ? requested_slot(slots, req, "sessionSlot")->session_opts : options(req);
    if (!opts) {
        exit(2);
    }
    bson_error_t error = {0};
    mongoc_client_session_t *session = mongoc_client_start_session(client, opts, &error);
    if (!stored) {
        mongoc_session_opts_destroy(opts);
    }
    if (!session) {
        bson_t issue = BSON_INITIALIZER;
        BSON_APPEND_BOOL(&issue, "sessionFailure", error.domain == MONGOC_ERROR_CLIENT &&
                         error.code == MONGOC_ERROR_CLIENT_SESSION_FAILURE);
        BSON_APPEND_UTF8(&issue, "message", error.message);
        BSON_APPEND_DOCUMENT(output, "error", &issue);
        bson_destroy(&issue);
    }
    return session;
}

static mongoc_transaction_opt_t *transaction_options(const bson_t *req) {
    mongoc_transaction_opt_t *opts = mongoc_transaction_opts_new();
    bson_iter_t it;
    if (bson_has_field(req, "level")) {
        mongoc_read_concern_t *rc = mongoc_read_concern_new();
        if (!mongoc_read_concern_set_level(rc, text(req, "level"))) {
            exit(2);
        }
        mongoc_transaction_opts_set_read_concern(opts, rc);
        mongoc_read_concern_destroy(rc);
    }
    if (bson_iter_init_find(&it, req, "w")) {
        mongoc_write_concern_t *wc = mongoc_write_concern_new();
        if (BSON_ITER_HOLDS_UTF8(&it) && !strcmp(bson_iter_utf8(&it, NULL), "majority")) {
            mongoc_write_concern_set_wmajority(wc, 0);
        } else if (BSON_ITER_HOLDS_INT32(&it)) {
            mongoc_write_concern_set_w(wc, bson_iter_int32(&it));
        } else {
            exit(2);
        }
        if (bson_iter_init_find(&it, req, "wtimeout")) {
            mongoc_write_concern_set_wtimeout_int64(wc, bson_iter_as_int64(&it));
        }
        mongoc_transaction_opts_set_write_concern(opts, wc);
        mongoc_write_concern_destroy(wc);
    }
    if (bson_iter_init_find(&it, req, "maxCommitTimeMS")) {
        mongoc_transaction_opts_set_max_commit_time_ms(opts, bson_iter_as_int64(&it));
    }
    return opts;
}

static bool transaction(mongoc_client_session_t *session, const char *api, settings_slot_t slots[2],
                        const bson_t *req, bson_t *output) {
    bson_error_t error = {0};
    bool success = true;
    if (!strcmp(api, "mongoc_client_session_with_transaction")) {
        mongoc_transaction_opt_t *opts = transaction_options(req);
        invoke_callback(session, opts, req, output);
        mongoc_transaction_opts_destroy(opts);
        return true;
    } else if (!strcmp(api, "mongoc_client_session_start_transaction")) {
        bson_iter_t it;
        if (!bson_iter_init_find(&it, req, "transactionSlot")) {
            mongoc_transaction_opt_t *opts = transaction_options(req);
            success = mongoc_client_session_start_transaction(session, opts, &error);
            mongoc_transaction_opts_destroy(opts);
        } else if (BSON_ITER_HOLDS_NULL(&it)) {
            success = mongoc_client_session_start_transaction(session, NULL, &error);
        } else {
            mongoc_transaction_opt_t *txn = requested_slot(slots, req, "transactionSlot")->txn;
            if (!txn) {
                exit(2);
            }
            success = mongoc_client_session_start_transaction(session, txn, &error);
        }
    } else if (!strcmp(api, "mongoc_client_session_commit_transaction")) {
        bson_t reply;
        success = mongoc_client_session_commit_transaction(session, &reply, &error);
        BSON_APPEND_DOCUMENT(output, "reply", &reply);
        if (bson_has_field(req, "inspectCommitLabels")) {
            bson_t labels = BSON_INITIALIZER;
            const char *names[] = {"TransientTransactionError", "UnknownTransactionCommitResult"};
            for (size_t i = 0; i < sizeof(names) / sizeof(*names); i++) {
                BSON_APPEND_BOOL(&labels, names[i], mongoc_error_has_label(&reply, names[i]));
            }
            BSON_APPEND_DOCUMENT(output, "commitLabels", &labels);
            bson_destroy(&labels);
        }
        bson_destroy(&reply);
    } else if (!strcmp(api, "mongoc_client_session_abort_transaction")) {
        success = mongoc_client_session_abort_transaction(session, &error);
    } else if (!strcmp(api, "mongoc_client_session_get_transaction_state")) {
        BSON_APPEND_INT32(output, "state", mongoc_client_session_get_transaction_state(session));
    } else if (!strcmp(api, "mongoc_client_session_in_transaction")) {
        BSON_APPEND_BOOL(output, "inTransaction", mongoc_client_session_in_transaction(session));
    } else {
        return false;
    }
    BSON_APPEND_BOOL(output, "success", success);
    if (!success) {
        bson_t issue = BSON_INITIALIZER;
        BSON_APPEND_BOOL(&issue, "invalidState", error.domain == MONGOC_ERROR_TRANSACTION &&
                         error.code == MONGOC_ERROR_TRANSACTION_INVALID_STATE);
        BSON_APPEND_BOOL(&issue, "server", error.domain == MONGOC_ERROR_SERVER);
        BSON_APPEND_INT32(&issue, "code", (int32_t)error.code);
        if (bson_has_field(req, "transferFaults")) {
            BSON_APPEND_BOOL(&issue, "streamSocket", error.domain == MONGOC_ERROR_STREAM &&
                             error.code == MONGOC_ERROR_STREAM_SOCKET);
        }
        BSON_APPEND_UTF8(&issue, "message", error.message);
        BSON_APPEND_DOCUMENT(output, "error", &issue);
        bson_destroy(&issue);
    }
    return true;
}

/* The two operations have a handle prerequisite. Preserve an immediate
 * start failure as-is and never turn it into a pair of operation errors. */
static void probe_session(mongoc_client_t *client, mongoc_client_session_t *session,
                          const char *collection, bson_t *output) {
    mongoc_collection_t *coll = mongoc_client_get_collection(client, "contract", collection);
    bson_t opts = BSON_INITIALIZER, empty = BSON_INITIALIZER;
    if (!mongoc_client_session_append(session, &opts, NULL)) exit(2);
    for (int i = 0; i < 2; ++i) {
        bson_error_t error = {0};
        bool ok;
        if (i == 0) {
            mongoc_cursor_t *cursor = mongoc_collection_find_with_opts(coll, &empty, &opts, NULL);
            const bson_t *row;
            while (mongoc_cursor_next(cursor, &row)) {}
            ok = !mongoc_cursor_error(cursor, &error);
            mongoc_cursor_destroy(cursor);
        } else {
            ok = mongoc_collection_insert_one(coll, &empty, &opts, NULL, &error);
        }
        bson_t observation = BSON_INITIALIZER;
        BSON_APPEND_BOOL(&observation, "success", ok);
        if (!ok) command_issue(&observation, &error);
        BSON_APPEND_DOCUMENT(output, i ? "write" : "read", &observation);
        bson_destroy(&observation);
    }
    bson_destroy(&opts);
    bson_destroy(&empty);
    mongoc_collection_destroy(coll);
}

bool invoke_session(mongoc_client_t *client, mongoc_client_session_t **session,
                    settings_slot_t slots[2], const bson_t *req, bson_t *output) {
    const char *api = text(req, "api");
    if (!strcmp(api, "mongoc_client_start_session")) {
        if (*session) {
            exit(2);
        }
        *session = start(client, slots, req, output);
        BSON_APPEND_BOOL(output, "success", *session != NULL);
        if (*session && bson_has_field(req, "probeUnsupported")) {
            probe_session(client, *session, text(req, "collection"), output);
            mongoc_client_session_destroy(*session);
            *session = NULL;
        }
        return true;
    }
    if (!*session) {
        return false;
    }
    if (!strcmp(api, "mongoc_session_opts_get_transaction_opts")) {
        transaction_value(mongoc_session_opts_get_transaction_opts(*session), output);
    } else if (!strcmp(api, "mongoc_client_session_get_client")) {
        BSON_APPEND_BOOL(output, "sameClient", client == mongoc_client_session_get_client(*session));
    } else if (!strcmp(api, "mongoc_client_session_get_opts")) {
        const mongoc_session_opt_t *opts = mongoc_client_session_get_opts(*session);
        BSON_APPEND_BOOL(output, "snapshot", mongoc_session_opts_get_snapshot(opts));
        BSON_APPEND_BOOL(output, "causal", mongoc_session_opts_get_causal_consistency(opts));
    } else if (!strcmp(api, "mongoc_client_session_get_dirty")) {
        BSON_APPEND_BOOL(output, "value", mongoc_client_session_get_dirty(*session));
    } else if (!strcmp(api, "mongoc_client_session_get_server_id")) {
        BSON_APPEND_INT64(output, "value", mongoc_client_session_get_server_id(*session));
    } else if (!strcmp(api, "mongoc_client_session_append")) {
        bson_t view, opts;
        subdoc(req, "input", &view);
        bson_copy_to(&view, &opts);
        bson_destroy(&view);
        bson_error_t error = {0};
        bool ok = mongoc_client_session_append(*session, &opts, &error);
        BSON_APPEND_BOOL(output, "success", ok);
        BSON_APPEND_DOCUMENT(output, "value", &opts);
        bson_destroy(&opts);
        return true;
    } else if (!strcmp(api, "mongoc_client_session_get_lsid")) {
        BSON_APPEND_DOCUMENT(output, "lsid", mongoc_client_session_get_lsid(*session));
    } else if (!strcmp(api, "mongoc_client_session_get_operation_time")) {
        uint32_t timestamp, increment;
        mongoc_client_session_get_operation_time(*session, &timestamp, &increment);
        BSON_APPEND_TIMESTAMP(output, "operationTime", timestamp, increment);
    } else if (!strcmp(api, "mongoc_client_session_advance_operation_time")) {
        bson_iter_t it;
        if (!bson_iter_init_find(&it, req, "time") || !BSON_ITER_HOLDS_TIMESTAMP(&it)) {
            exit(2);
        }
        uint32_t timestamp, increment;
        bson_iter_timestamp(&it, &timestamp, &increment);
        mongoc_client_session_advance_operation_time(*session, timestamp, increment);
    } else if (!strcmp(api, "mongoc_client_session_get_cluster_time")) {
        const bson_t *value = mongoc_client_session_get_cluster_time(*session);
        if (value) {
            BSON_APPEND_DOCUMENT(output, "cluster", value);
        } else {
            BSON_APPEND_NULL(output, "cluster");
        }
    } else if (!strcmp(api, "mongoc_client_session_advance_cluster_time")) {
        bson_t cluster;
        subdoc(req, "cluster", &cluster);
        mongoc_client_session_advance_cluster_time(*session, &cluster);
        bson_destroy(&cluster);
    } else if (!strcmp(api, "mongoc_client_session_get_snapshot_time")) {
        uint32_t timestamp = 0, increment = 0;
        bson_error_t error = {0};
        bool available = mongoc_client_session_get_snapshot_time(*session, &timestamp, &increment, &error);
        BSON_APPEND_BOOL(output, "success", available);
        if (available) {
            BSON_APPEND_TIMESTAMP(output, "time", timestamp, increment);
        }
        if (error.domain) {
            bson_t issue = BSON_INITIALIZER;
            BSON_APPEND_BOOL(&issue, "sessionFailure", error.domain == MONGOC_ERROR_CLIENT &&
                             error.code == MONGOC_ERROR_CLIENT_SESSION_FAILURE);
            BSON_APPEND_UTF8(&issue, "message", error.message);
            BSON_APPEND_DOCUMENT(output, "error", &issue);
            bson_destroy(&issue);
        }
        return true;
    } else if (!strcmp(api, "mongoc_client_session_destroy")) {
        mongoc_client_session_destroy(*session);
        *session = NULL;
    } else {
        return transaction(*session, api, slots, req, output);
    }
    BSON_APPEND_BOOL(output, "success", true);
    return true;
}
