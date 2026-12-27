/* MONGODB-OIDC conformance at the dedicated loopback protocol fixture.
 * Return fixed, deliberately non-credential test strings only. */
#include "driver.h"
#include <pthread.h>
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
    stop = (cancel && !strcmp(text(req, "oidcCancel"), "stop")) ||
           (req && bson_has_field(req, "oidcNull"));
    if (trace && events) exit(2);
    trace = events;
    count = 0;
}

bool oidc_closed(void) {
    return !trace && !callback && !pool && !standalone;
}

/* OIDC machine example 1.2 checks a single callback across a shared pool.
 * Collect the per-thread counts independently and publish them after join. */
typedef struct {
    pthread_barrier_t *first;
    uint32_t reads;
} reader_t;

static pthread_mutex_t fixture_lock = PTHREAD_MUTEX_INITIALIZER;

static mongoc_oidc_credential_t *MONGOC_CALL pooled_fixture(mongoc_oidc_callback_params_t *params) {
    if (pthread_mutex_lock(&fixture_lock)) exit(2);
    mongoc_oidc_credential_t *value = fixture(params);
    if (pthread_mutex_unlock(&fixture_lock)) exit(2);
    return value;
}

static void *reads(void *arg) {
    reader_t *reader = arg;
    for (int i = 0; i < 100; ++i) {
        mongoc_client_t *client = mongoc_client_pool_pop(pool);
        if (!client) exit(2);
        if (!i) {
            int rc = pthread_barrier_wait(reader->first);
            if (rc && rc != PTHREAD_BARRIER_SERIAL_THREAD) exit(2);
        }
        mongoc_collection_t *coll = mongoc_client_get_collection(client, "test", "collName");
        bson_t filter = BSON_INITIALIZER;
        bson_error_t error = {0};
        mongoc_cursor_t *cursor = mongoc_collection_find_with_opts(coll, &filter, NULL, NULL);
        const bson_t *row = NULL;
        if (!mongoc_cursor_next(cursor, &row) && !mongoc_cursor_error(cursor, &error)) ++reader->reads;
        mongoc_cursor_destroy(cursor);
        bson_destroy(&filter);
        mongoc_collection_destroy(coll);
        mongoc_client_pool_push(pool, client);
    }
    return NULL;
}

static void read_pool(mongoc_client_t *client, const bson_t *req, bson_t *out) {
    enum { N = 10 };
    bson_iter_t it;
    if (pool || callback || trace ||
        !bson_iter_init_find(&it, req, "threads") || !BSON_ITER_HOLDS_INT32(&it) || bson_iter_int32(&it) != N ||
        !bson_iter_init_find(&it, req, "finds") || !BSON_ITER_HOLDS_INT32(&it) || bson_iter_int32(&it) != 100) exit(2);
    pthread_t threads[N];
    reader_t workers[N] = {0};
    pthread_barrier_t barrier;
    if (pthread_barrier_init(&barrier, NULL, N)) exit(2);
    pool = mongoc_client_pool_new(mongoc_client_get_uri(client));
    callback = mongoc_oidc_callback_new_with_user_data(pooled_fixture, &invocation);
    if (!pool || !callback || !mongoc_client_pool_set_oidc_callback(pool, callback)) exit(2);
    bson_t callbacks = BSON_INITIALIZER;
    oidc_collect(&callbacks, NULL);
    for (int i = 0; i < N; ++i) {
        workers[i].first = &barrier;
        if (pthread_create(&threads[i], NULL, reads, &workers[i])) exit(2);
    }
    bson_t counts = BSON_INITIALIZER;
    for (int i = 0; i < N; ++i) {
        if (pthread_join(threads[i], NULL)) exit(2);
        char key[8];
        int len = snprintf(key, sizeof(key), "%d", i);
        bson_append_int32(&counts, key, len, (int32_t)workers[i].reads);
    }
    if (pthread_barrier_destroy(&barrier)) exit(2);
    mongoc_client_pool_destroy(pool);
    pool = NULL;
    mongoc_oidc_callback_destroy(callback);
    callback = NULL;
    oidc_collect(NULL, NULL);
    BSON_APPEND_ARRAY(out, "oidcCallbacks", &callbacks);
    BSON_APPEND_ARRAY(out, "reads", &counts);
    bson_destroy(&counts);
    bson_destroy(&callbacks);
}

void invoke_oidc(mongoc_client_t *client, const bson_t *req, bson_t *out) {
    const char *api = text(req, "api");
    bool ok = true;
    if (!strcmp(api, "mongoc_client_pool_new") && bson_has_field(req, "oidcPooledReads")) {
        read_pool(client, req, out);
    } else if (!strcmp(api, "mongoc_uri_new_with_error")) {
        /* Parse only the fixed public configuration example. No client is constructed. */
        bson_error_t error = {0};
        const char *uri = text(req, "oidcUri");
        if (strcmp(uri, "mongodb://localhost:27017/?retryReads=false&authMechanism=MONGODB-OIDC"
                        "&authMechanismProperties=ENVIRONMENT:azure,ALLOWED_HOSTS:")) exit(2);
        mongoc_uri_t *test_uri = mongoc_uri_new_with_error(uri, &error);
        ok = test_uri != NULL;
        BSON_APPEND_BOOL(out, "invalidArgument", error.domain == MONGOC_ERROR_COMMAND &&
                         error.code == MONGOC_ERROR_COMMAND_INVALID_ARG);
        BSON_APPEND_BOOL(out, "unsupported", strstr(error.message, "Unsupported") != NULL);
        mongoc_uri_destroy(test_uri);
    } else if (!pool && !strcmp(api, "mongoc_client_pool_new")) {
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
