/* Exercise public session APIs and retain the handle for this client only. */
#include "driver.h"
#include <stdlib.h>
#include <string.h>

static mongoc_client_session_t *start(mongoc_client_t *client, const bson_t *req, bson_t *output) {
    mongoc_session_opt_t *opts = mongoc_session_opts_new();
    bson_iter_t it;
    if (bson_iter_init_find(&it, req, "causalConsistency")) {
        mongoc_session_opts_set_causal_consistency(opts, bson_iter_bool(&it));
    }
    if (bson_iter_init_find(&it, req, "snapshot")) {
        mongoc_session_opts_set_snapshot(opts, bson_iter_bool(&it));
    }
    bson_error_t error = {0};
    mongoc_client_session_t *session = mongoc_client_start_session(client, opts, &error);
    mongoc_session_opts_destroy(opts);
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

static bool begin_transaction(mongoc_client_session_t *session, const bson_t *req,
                              bson_error_t *error) {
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
        mongoc_write_concern_set_w(wc, bson_iter_int32(&it));
        if (bson_iter_init_find(&it, req, "wtimeout")) {
            mongoc_write_concern_set_wtimeout_int64(wc, bson_iter_as_int64(&it));
        }
        mongoc_transaction_opts_set_write_concern(opts, wc);
        mongoc_write_concern_destroy(wc);
    }
    if (bson_iter_init_find(&it, req, "maxCommitTimeMS")) {
        mongoc_transaction_opts_set_max_commit_time_ms(opts, bson_iter_as_int64(&it));
    }
    bool ok = mongoc_client_session_start_transaction(session, opts, error);
    mongoc_transaction_opts_destroy(opts);
    return ok;
}

static bool transaction(mongoc_client_session_t *session, const char *api, const bson_t *req,
                        bson_t *output) {
    bson_error_t error = {0};
    bool success = true;
    if (!strcmp(api, "mongoc_client_session_start_transaction")) {
        success = begin_transaction(session, req, &error);
    } else if (!strcmp(api, "mongoc_client_session_commit_transaction")) {
        bson_t reply;
        success = mongoc_client_session_commit_transaction(session, &reply, &error);
        BSON_APPEND_DOCUMENT(output, "reply", &reply);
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
        BSON_APPEND_UTF8(&issue, "message", error.message);
        BSON_APPEND_DOCUMENT(output, "error", &issue);
        bson_destroy(&issue);
    }
    return true;
}

bool invoke_session(mongoc_client_t *client, mongoc_client_session_t **session,
                    const bson_t *req, bson_t *output) {
    const char *api = text(req, "api");
    if (!strcmp(api, "mongoc_client_start_session")) {
        if (*session) {
            exit(2);
        }
        *session = start(client, req, output);
        BSON_APPEND_BOOL(output, "success", *session != NULL);
        return true;
    }
    if (!*session) {
        return false;
    }
    if (!strcmp(api, "mongoc_client_session_get_lsid")) {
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
        return transaction(*session, api, req, output);
    }
    BSON_APPEND_BOOL(output, "success", true);
    return true;
}
