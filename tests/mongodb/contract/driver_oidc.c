/* MONGODB-OIDC conformance at the dedicated loopback protocol fixture.
 * Return fixed, deliberately non-credential test strings only. */
#include "driver.h"
#include <stdlib.h>
#include <string.h>

static mongoc_oidc_callback_t *callback;
static int invocation;
static bson_t *trace;
static uint32_t count;

static mongoc_client_pool_t *pool;
static mongoc_oidc_credential_t *standalone;
static bool cancel;
static bool stop;

static void expiry(mongoc_oidc_credential_t *cred, bson_t *doc, const char *key) {
    const int64_t *value = mongoc_oidc_credential_get_expires_in(cred);
    if (value) BSON_APPEND_INT64(doc, key, *value);
    else BSON_APPEND_NULL(doc, key);
}

static mongoc_oidc_credential_t *MONGOC_CALL fixture(mongoc_oidc_callback_params_t *params) {
    if (!trace || invocation >= 4) exit(2);
    mongoc_oidc_credential_t *cred = NULL;
    const int64_t *timeout = mongoc_oidc_callback_params_get_timeout(params);
    int64_t now = bson_get_monotonic_time();
    bson_t row = BSON_INITIALIZER, calls;
    BSON_APPEND_INT32(&row, "index", ++invocation);
    BSON_APPEND_DOCUMENT_BEGIN(&row, "calls", &calls);
    BSON_APPEND_INT32(&calls, "mongoc_oidc_callback_params_get_version", mongoc_oidc_callback_params_get_version(params));
    BSON_APPEND_BOOL(&calls, "mongoc_oidc_callback_params_get_user_data",
                     mongoc_oidc_callback_params_get_user_data(params) == &invocation);
    BSON_APPEND_BOOL(&calls, "mongoc_oidc_callback_params_get_username",
                     mongoc_oidc_callback_params_get_username(params) != NULL);
    BSON_APPEND_BOOL(&calls, "mongoc_oidc_callback_params_get_timeout",
                     timeout && *timeout >= now && *timeout <= now + 60000000);
    if (cancel) {
        BSON_APPEND_BOOL(&calls, "mongoc_oidc_callback_params_cancel_with_timeout",
                         mongoc_oidc_callback_params_cancel_with_timeout(params) == NULL);
    }
    if (!stop) {
        char *label = bson_strdup_printf("local-protocol-fixture-%d", invocation);
        cred = invocation % 2 == 0 ? mongoc_oidc_credential_new_with_expires_in(label, 60000)
                                  : mongoc_oidc_credential_new(label);
        if (!cred) exit(2);
        const char *copy = mongoc_oidc_credential_get_access_token(cred);
        BSON_APPEND_BOOL(&calls, "mongoc_oidc_credential_get_access_token", copy && !strcmp(copy, label));
        expiry(cred, &calls, "mongoc_oidc_credential_get_expires_in");
        bson_free(label);
    }
    bson_append_document_end(&row, &calls);
    char key[16];
    const char *name;
    bson_uint32_to_string(count++, &name, key, sizeof key);
    BSON_APPEND_DOCUMENT(trace, name, &row);
    bson_destroy(&row);
    /* Ownership transfers to libmongoc on return. */
    return cred;
}

void oidc_collect(bson_t *events, const bson_t *req) {
    cancel = req && bson_has_field(req, "oidcCancel");
    stop = cancel && !strcmp(text(req, "oidcCancel"), "stop");
    if (trace && events) exit(2);
    trace = events;
    count = 0;
}

bool oidc_closed(void) {
    return !trace && !callback && !pool && !standalone;
}

void invoke_oidc(mongoc_client_t *client, const bson_t *req, bson_t *out) {
    const char *api = text(req, "api");
    bool ok = true;
    if (!pool && !strcmp(api, "mongoc_client_pool_new")) {
        pool = mongoc_client_pool_new(mongoc_client_get_uri(client));
        ok = pool != NULL;
    } else if (pool && !strcmp(api, "mongoc_client_pool_destroy")) {
        mongoc_client_pool_destroy(pool);
        pool = NULL;
    } else if (pool && callback && !strcmp(api, "mongoc_client_pool_set_oidc_callback")) {
        ok = mongoc_client_pool_set_oidc_callback(pool, callback);
    } else if (!standalone && !strcmp(api, "mongoc_oidc_credential_new")) {
        standalone = mongoc_oidc_credential_new("local-protocol-fixture");
        ok = standalone != NULL;
    } else if (!standalone && !strcmp(api, "mongoc_oidc_credential_new_with_expires_in")) {
        bson_iter_t it;
        if (!bson_iter_init_find(&it, req, "expires") || !BSON_ITER_HOLDS_INT32(&it)) exit(2);
        standalone = mongoc_oidc_credential_new_with_expires_in("local-protocol-fixture", bson_iter_int32(&it));
        ok = standalone != NULL;
    } else if (standalone && !strcmp(api, "mongoc_oidc_credential_get_access_token")) {
        const char *token = mongoc_oidc_credential_get_access_token(standalone);
        BSON_APPEND_BOOL(out, "sameValue", token && !strcmp(token, "local-protocol-fixture"));
    } else if (standalone && !strcmp(api, "mongoc_oidc_credential_get_expires_in")) {
        expiry(standalone, out, "expires");
    } else if (standalone && !strcmp(api, "mongoc_oidc_credential_destroy")) {
        mongoc_oidc_credential_destroy(standalone);
        standalone = NULL;
    } else if (!callback && !strcmp(api, "mongoc_oidc_callback_new")) {
        callback = mongoc_oidc_callback_new(fixture);
        ok = callback != NULL;
    } else if (!callback && !strcmp(api, "mongoc_oidc_callback_new_with_user_data")) {
        callback = mongoc_oidc_callback_new_with_user_data(fixture, &invocation);
        ok = callback != NULL;
    } else if (!callback) {
        exit(2);
    } else if (!strcmp(api, "mongoc_oidc_callback_get_fn")) {
        BSON_APPEND_BOOL(out, "sameFunction", mongoc_oidc_callback_get_fn(callback) == fixture);
    } else if (!strcmp(api, "mongoc_oidc_callback_get_user_data")) {
        void *data = mongoc_oidc_callback_get_user_data(callback);
        if (data && data != &invocation) exit(2);
        BSON_APPEND_BOOL(out, "hasData", data != NULL);
    } else if (!strcmp(api, "mongoc_oidc_callback_set_user_data")) {
        mongoc_oidc_callback_set_user_data(callback, &invocation);
    } else if (!strcmp(api, "mongoc_client_set_oidc_callback")) {
        ok = mongoc_client_set_oidc_callback(client, callback);
    } else if (!strcmp(api, "mongoc_oidc_callback_destroy")) {
        mongoc_oidc_callback_destroy(callback);
        callback = NULL;
    } else {
        exit(2);
    }
    BSON_APPEND_BOOL(out, "success", ok);
}
