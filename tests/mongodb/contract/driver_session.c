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
    if (!strcmp(api, "mongoc_client_session_get_lsid")) {
        if (!*session) {
            exit(2);
        }
        BSON_APPEND_DOCUMENT(output, "lsid", mongoc_client_session_get_lsid(*session));
    } else if (!strcmp(api, "mongoc_client_session_destroy")) {
        mongoc_client_session_destroy(*session);
        *session = NULL;
    } else {
        return false;
    }
    BSON_APPEND_BOOL(output, "success", true);
    return true;
}
