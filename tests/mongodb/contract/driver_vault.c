/* Private ClientEncryption histories, one program per process.
 * Key operations use local providers or an always-refused loopback fixture.
 * Nonlocal sample documents can only be constructed and destroyed. */
#include "driver.h"
#include <mongocrypt.h>
#include <stdlib.h>
#include <string.h>

static mongoc_client_encryption_opts_t *options;
static mongoc_auto_encryption_opts_t *automatic;
static bool bypass;
static mongoc_client_encryption_t *encryption;
static mongoc_client_encryption_t *second_encryption;
static mongoc_client_encryption_datakey_opts_t *datakey;
static mongoc_client_encryption_encrypt_opts_t *encrypt_opts;
static mongoc_client_encryption_encrypt_range_opts_t *range_opts;
static mongoc_client_encryption_rewrap_many_datakey_result_t *rewrap;

bool monitor_vault_pool(mongoc_client_pool_t *pool, void *monitor, bool keys);
static mongoc_client_pool_t *application_pool, *key_pool;
static mongoc_client_t *borrowed[2];

/* This fixture exercises the callback before any transport exists. It cannot create a stream. */
#define PARAMS "mongoc_kms_connect_callback_params_"
static struct {
    mongoc_kms_connect_callback_t *handle;
    enum { DETAIL, DEFAULT_MESSAGE, NO_ERROR } mode;
    bool installed, configured, constructor_only, cloud_master, rotating;
    const char *cloud;
    uint32_t count;
    bson_t *calls;
} connection;

static mongoc_stream_t *decline(mongoc_kms_connect_callback_params_t *params) {
    bson_t row = BSON_INITIALIZER;
    const char *host = mongoc_kms_connect_callback_params_get_host(params);
    BSON_APPEND_UTF8(&row, PARAMS "get_host", host ? host : "");
    BSON_APPEND_INT32(&row, PARAMS "get_port", mongoc_kms_connect_callback_params_get_port(params));
    BSON_APPEND_BOOL(&row, PARAMS "get_user_data", mongoc_kms_connect_callback_params_get_user_data(params) == &connection);
    if (connection.mode != NO_ERROR) {
        const char *reason = connection.mode == DETAIL ? "declined by fixture" : NULL;
        mongoc_stream_t *result = mongoc_kms_connect_callback_params_set_error(params, reason);
        BSON_APPEND_BOOL(&row, PARAMS "set_error", result == NULL);
    }
    if (!connection.calls) exit(2);
    append_doc(connection.calls, connection.count++, &row);
    bson_destroy(&row);
    return NULL;
}
#undef PARAMS

static void connect_option(const bson_t *req, bson_t *out) {
    const char *api = text(req, "api");
    if ((!automatic && !options) || encryption || connection.configured) exit(2);
    if (!strcmp(api, "mongoc_kms_connect_callback_new_with_user_data")) {
        if (connection.handle || connection.calls) exit(2);
        const char *mode = text(req, "behavior");
        if (!strcmp(mode, "detail")) connection.mode = DETAIL;
        else if (!strcmp(mode, "default")) connection.mode = DEFAULT_MESSAGE;
        else if (!strcmp(mode, "silent")) connection.mode = NO_ERROR;
        else exit(2);
        connection.calls = bson_new();
        connection.handle = mongoc_kms_connect_callback_new_with_user_data(decline, &connection);
        BSON_APPEND_BOOL(out, "success", connection.handle != NULL);
        return;
    }
    if (!connection.handle) exit(2);
    if (!strcmp(api, "mongoc_kms_connect_callback_destroy") && connection.installed) {
        mongoc_kms_connect_callback_destroy(connection.handle);
        connection.handle = NULL;
    } else if (automatic && !strcmp(api, "mongoc_auto_encryption_opts_set_kms_connect_callback")) {
        mongoc_auto_encryption_opts_set_kms_connect_callback(automatic, connection.handle);
        connection.installed = true;
    } else if (options && !strcmp(api, "mongoc_client_encryption_opts_set_kms_connect_callback")) {
        mongoc_client_encryption_opts_set_kms_connect_callback(options, connection.handle);
        connection.installed = true;
    } else exit(2);
    BSON_APPEND_BOOL(out, "success", true);
}

static void declined_kmip(const bson_t *req) {
    if (!connection.installed || connection.configured || connection.handle || !connection.calls) exit(2);
    bson_t providers, kmip;
    subdoc(req, "providers", &providers);
    subdoc(&providers, "kmip", &kmip);
    if (bson_count_keys(&providers) != 1 || bson_count_keys(&kmip) != 1 ||
        strcmp(text(&kmip, "endpoint"), "127.0.0.1:1")) exit(2);
    if (automatic) mongoc_auto_encryption_opts_set_kms_providers(automatic, &providers);
    else mongoc_client_encryption_opts_set_kms_providers(options, &providers);
    connection.configured = true;
    bson_destroy(&kmip);
    bson_destroy(&providers);
}

/* Rotation can add exactly one local source to the refusal-only destination. */
static void check_provider_count(const bson_t *req, const bson_t *providers) {
    connection.rotating = bson_has_field(req, "localRotation");
    if (bson_count_keys(providers) != (connection.rotating ? 2u : 1u)) exit(2);
    if (!connection.rotating) return;
    bson_t local;
    bson_iter_t it;
    subdoc(providers, "local", &local);
    if (!bson_iter_init_find(&it, &local, "key")) exit(2);
    const bson_value_t *key = bson_iter_value(&it);
    if (bson_count_keys(&local) != 1 || key->value_type != BSON_TYPE_BINARY ||
        key->value.v_binary.subtype != BSON_SUBTYPE_BINARY || key->value.v_binary.data_len != 96) exit(2);
    bson_destroy(&local);
}

/* These labels cannot be replaced with external credentials. The installed
 * callback returns NULL before any stream can be opened, including on retry. */
static void declined_aws(const bson_t *req) {
    if (!options || automatic || encryption || !connection.installed || connection.configured ||
        connection.handle || !connection.calls || connection.mode != DETAIL) exit(2);
    bson_t providers, settings;
    subdoc(req, "providers", &providers);
    const char *label = bson_has_field(&providers, "aws") ? "aws" : "aws:name1";
    subdoc(&providers, label, &settings);
    check_provider_count(req, &providers);
    if (bson_count_keys(&settings) != 2 ||
        strcmp(text(&settings, "accessKeyId"), "fixture-accessKeyId") ||
        strcmp(text(&settings, "secretAccessKey"), "fixture-secretAccessKey")) exit(2);
    mongoc_client_encryption_opts_set_kms_providers(options, &providers);
    connection.cloud = label;
    connection.configured = true;
    bson_destroy(&settings);
    bson_destroy(&providers);
}

static void declined_token(const bson_t *req) {
    static const char *labels[] = {"azure", "azure:name1", "gcp", "gcp:name1"};
    if (!options || automatic || encryption || !connection.installed || connection.configured ||
        connection.handle || !connection.calls || connection.mode != DETAIL) exit(2);
    bson_t providers, settings;
    subdoc(req, "providers", &providers);
    check_provider_count(req, &providers);
    for (size_t i = 0; i < sizeof labels / sizeof *labels; i++) {
        if (bson_has_field(&providers, labels[i])) connection.cloud = labels[i];
    }
    if (!connection.cloud) exit(2);
    subdoc(&providers, connection.cloud, &settings);
    bson_t fixed = BSON_INITIALIZER;
    BSON_APPEND_UTF8(&fixed, "accessToken", "fixture-accessToken");
    if (!bson_equal(&settings, &fixed)) exit(2);
    mongoc_client_encryption_opts_set_kms_providers(options, &providers);
    connection.configured = true;
    bson_destroy(&fixed);
    bson_destroy(&settings);
    bson_destroy(&providers);
}

/* No ambient credentials or external address are accepted. Even a
 * syntactically complete input can only reach the refusing callback. */
static void check_token_master(const bson_t *master) {
    const bool azure = !strncmp(connection.cloud, "azure", 5);
    const char *names[] = {azure ? "keyVaultEndpoint" : "endpoint", "keyName", "keyVersion",
                           "invalid", "projectId", "location", "keyRing"};
    const char *values[] = {"127.0.0.1:1", "k", "v", NULL, "p", "l", "r"};
    const size_t fields = azure ? 4 : 7;
    unsigned seen = 0;
    bson_iter_t field;
    if (connection.cloud_master || !connection.calls || !bson_iter_init(&field, master)) exit(2);
    while (bson_iter_next(&field)) {
        size_t i = 0;
        while (i < fields && strcmp(bson_iter_key(&field), names[i])) i++;
        if (i == fields || (seen & (1u << i))) exit(2);
        seen |= 1u << i;
        if (!values[i]) {
            if (!BSON_ITER_HOLDS_BOOL(&field) || !bson_iter_bool(&field)) exit(2);
        } else if (BSON_ITER_HOLDS_INT32(&field)) {
            if (bson_iter_int32(&field) != 1) exit(2);
        } else {
            if (!BSON_ITER_HOLDS_UTF8(&field)) exit(2);
            uint32_t n;
            const char *s = bson_iter_utf8(&field, &n);
            if (n != strlen(values[i]) || memcmp(s, values[i], n)) exit(2);
        }
    }
    /* Azure requires the endpoint. GCP would have a default, so even
     * the invalid GCP masterKey examples must include that field. */
    if (!azure && !(seen & 1u)) exit(2);
    connection.cloud_master = true;
}

static void check_aws_master(const bson_t *master) {
    if (connection.cloud_master || !connection.calls) exit(2);
    bson_iter_t field;
    if (!bson_iter_init(&field, master)) exit(2);
    unsigned seen = 0;
    while (bson_iter_next(&field)) {
        const char *key = bson_iter_key(&field);
        unsigned bit;
        if (!strcmp(key, "region") || !strcmp(key, "key")) {
            bit = !strcmp(key, "key") ? 1 : 2;
            if (BSON_ITER_HOLDS_INT32(&field)) {
                if (bson_iter_int32(&field) != 1) exit(2);
            } else {
                const char *value = text(master, key);
                if (bit == 1 ? strcmp(value, "k") : (strcmp(value, "r") && strcmp(value, "invalid"))) exit(2);
            }
        } else if (!strcmp(key, "endpoint")) {
            bit = 4;
            if (strcmp(text(master, key), "127.0.0.1:1")) exit(2);
        } else if (!strcmp(key, "invalid")) {
            bit = 8;
            if (!BSON_ITER_HOLDS_BOOL(&field) || !bson_iter_bool(&field)) exit(2);
        } else {
            exit(2);
        }
        if (seen & bit) exit(2);
        seen |= bit;
    }
    connection.cloud_master = true;
}

/* The registered constructor programs supply only fixed string fields.
 * Require a refusing callback even though no operation is permitted. */
static void constructor_providers(const bson_t *req) {
    if (!options || automatic || encryption || !connection.installed || connection.configured ||
        connection.handle || !connection.calls) exit(2);
    bson_t providers;
    subdoc(req, "providers", &providers);
    unsigned count = bson_count_keys(&providers);
    if (count != 3 && count != 5) exit(2);
    const char *names[] = {"aws", "azure", "gcp", "kmip", "local"};
    const unsigned sizes[] = {2, 3, 2, 1, 1};
    for (unsigned i = 0; i < count; i++) {
        bson_t doc;
        bson_iter_t field;
        subdoc(&providers, names[i], &doc);
        if (bson_count_keys(&doc) != sizes[i] || !bson_iter_init(&field, &doc)) exit(2);
        while (bson_iter_next(&field)) {
            if (!BSON_ITER_HOLDS_UTF8(&field) || !*bson_iter_utf8(&field, NULL)) exit(2);
        }
        bson_destroy(&doc);
    }
    mongoc_client_encryption_opts_set_kms_providers(options, &providers);
    connection.configured = connection.constructor_only = true;
    bson_destroy(&providers);
}

static bool options_closed(void) {
    return !automatic && !options && !encryption && !datakey && !encrypt_opts && !range_opts && !rewrap &&
           !connection.handle && !connection.calls;
}

bool vault_closed(void) {
    return options_closed() && !second_encryption && !application_pool && !key_pool && !borrowed[0] && !borrowed[1];
}

static bool local_name(const char *name) {
    return !strcmp(name, "local") || !strcmp(name, "local:name1") || !strcmp(name, "local:name2");
}

static const bson_value_t *argument(bson_iter_t *it, const bson_t *doc, const char *name) {
    if (!bson_iter_init_find(it, doc, name)) exit(2);
    return bson_iter_value(it);
}

static int32_t integer(const bson_t *doc, const char *name) {
    bson_iter_t it;
    if (!bson_iter_init_find(&it, doc, name) || !BSON_ITER_HOLDS_INT32(&it)) exit(2);
    return bson_iter_int32(&it);
}

static struct {
    int calls;
    bool wrong_context;
    bool nonempty_params;
    bool nonempty_output;
    enum { EMPTY, PROVIDED, CUSTOM_ERROR, NO_DETAIL } response;
    uint8_t key[96];
} credentials;

static bool provide_local(void *data, const bson_t *params, bson_t *providers, bson_error_t *error) {
    credentials.calls++;
    if (data != &credentials) credentials.wrong_context = true;
    if (!params || !bson_empty(params)) credentials.nonempty_params = true;
    if (!providers || !bson_empty(providers)) credentials.nonempty_output = true;
    if (credentials.response == CUSTOM_ERROR) {
        bson_set_error(error, MONGOC_ERROR_CLIENT_SIDE_ENCRYPTION, 1729, "local credential callback declined");
        return false;
    }
    if (credentials.response == NO_DETAIL) return false;
    if (credentials.response == PROVIDED) {
        bson_t local;
        BSON_APPEND_DOCUMENT_BEGIN(providers, "local", &local);
        BSON_APPEND_BINARY(&local, "key", BSON_SUBTYPE_BINARY, credentials.key, sizeof credentials.key);
        bson_append_document_end(providers, &local);
    }
    return true;
}

static void install_provider(const bson_t *req) {
    const char *behavior = text(req, "behavior");
    if (!strcmp(behavior, "empty")) credentials.response = EMPTY;
    else if (!strcmp(behavior, "error")) credentials.response = CUSTOM_ERROR;
    else if (!strcmp(behavior, "silent")) credentials.response = NO_DETAIL;
    else if (!strcmp(behavior, "provide")) {
        bson_iter_t it;
        const bson_value_t *value = argument(&it, req, "material");
        if (value->value_type != BSON_TYPE_BINARY || value->value.v_binary.subtype != BSON_SUBTYPE_BINARY ||
            value->value.v_binary.data_len != sizeof credentials.key) exit(2);
        memcpy(credentials.key, value->value.v_binary.data, sizeof credentials.key);
        credentials.response = PROVIDED;
    } else exit(2);
    if (automatic) mongoc_auto_encryption_opts_set_kms_credential_provider_callback(automatic, provide_local, &credentials);
    else mongoc_client_encryption_opts_set_kms_credential_provider_callback(options, provide_local, &credentials);
}

void vault_observe(const bson_t *req, bson_t *out) {
    if (bson_has_field(req, "observeConnection")) {
        if (!connection.configured || !connection.calls) exit(2);
        BSON_APPEND_ARRAY(out, "kmsCalls", connection.calls);
        bson_destroy(connection.calls);
        connection.calls = NULL;
    }
    if (!bson_has_field(req, "observeCredentials")) return;
    bson_t data;
    BSON_APPEND_DOCUMENT_BEGIN(out, "credentials", &data);
    BSON_APPEND_INT32(&data, "calls", credentials.calls);
    BSON_APPEND_BOOL(&data, "sameContext", !credentials.wrong_context);
    BSON_APPEND_BOOL(&data, "emptyParams", !credentials.nonempty_params);
    BSON_APPEND_BOOL(&data, "emptyOutput", !credentials.nonempty_output);
    bson_append_document_end(out, &data);
}

static void empty_tls(const bson_t *req) {
    bson_t tls;
    subdoc(req, "tls", &tls);
    if (!bson_empty(&tls)) exit(2);
    if (automatic) mongoc_auto_encryption_opts_set_tls_opts(automatic, &tls);
    else mongoc_client_encryption_opts_set_tls_opts(options, &tls);
    bson_destroy(&tls);
}

static void providers_option(const bson_t *req) {
    if (bson_has_field(req, "declineConnection")) {
        declined_kmip(req);
        return;
    }
    bson_t providers;
    bson_iter_t entry;
    subdoc(req, "providers", &providers);
    if (bson_empty(&providers) || !bson_iter_init(&entry, &providers)) exit(2);
    while (bson_iter_next(&entry)) {
        bson_iter_t it;
        if (bson_has_field(req, "onDemand")) {
            if (strcmp(bson_iter_key(&entry), "local") || !BSON_ITER_HOLDS_DOCUMENT(&entry) ||
                !bson_iter_recurse(&entry, &it) || bson_iter_next(&it) || bson_iter_next(&entry)) exit(2);
            break;
        }
        if (!local_name(bson_iter_key(&entry)) || !BSON_ITER_HOLDS_DOCUMENT(&entry) ||
            !bson_iter_recurse(&entry, &it) || !bson_iter_next(&it) || strcmp(bson_iter_key(&it), "key") ||
            !BSON_ITER_HOLDS_BINARY(&it)) exit(2);
        const bson_value_t *value = bson_iter_value(&it);
        if (value->value.v_binary.subtype != BSON_SUBTYPE_BINARY || value->value.v_binary.data_len != 96 ||
            bson_iter_next(&it)) exit(2);
    }
    if (automatic) {
        mongoc_auto_encryption_opts_set_kms_providers(automatic, &providers);
    } else {
        mongoc_client_encryption_opts_set_kms_providers(options, &providers);
    }
    bson_destroy(&providers);
}

static mongoc_client_pool_t **pool_for(const bson_t *req) {
    const char *owner = text(req, "qePool");
    if (!strcmp(owner, "application")) return &application_pool;
    if (!strcmp(owner, "vault")) return &key_pool;
    exit(2);
}

static mongoc_client_t **borrower(const bson_t *req) {
    int32_t slot = integer(req, "borrower");
    if (slot < 0 || slot >= 2) exit(2);
    return &borrowed[slot];
}

/* Both pools use the fixture URI. The key pool must be destroyed last. */
static void pool_operation(mongoc_client_t *client, void *monitor, const bson_t *req, bson_t *out) {
    const char *api = text(req, "api");
    mongoc_client_pool_t **pool = pool_for(req);
    bson_error_t error = {0};
    bool ok = true;
    if (!options_closed()) exit(2);
    if (!strcmp(api, "mongoc_client_pool_new_with_error")) {
        if (*pool) exit(2);
        *pool = mongoc_client_pool_new_with_error(mongoc_client_get_uri(client), &error);
        ok = *pool && mongoc_client_pool_set_error_api(*pool, MONGOC_ERROR_API_VERSION_2) &&
             monitor_vault_pool(*pool, monitor, pool == &key_pool);
    } else if (!*pool) {
        exit(2);
    } else if (!strcmp(api, "mongoc_client_pool_destroy")) {
        if (borrowed[0] || borrowed[1] || (pool == &key_pool && application_pool)) exit(2);
        mongoc_client_pool_destroy(*pool);
        *pool = NULL;
    } else {
        if (pool != &application_pool) exit(2);
        mongoc_client_t **handle = borrower(req);
        if (!strcmp(api, "mongoc_client_pool_pop")) {
            if (*handle) exit(2);
            *handle = mongoc_client_pool_pop(*pool);
            ok = *handle != NULL;
        } else if (!*handle) {
            exit(2);
        } else if (!strcmp(api, "mongoc_client_pool_push")) {
            mongoc_client_pool_push(*pool, *handle);
            *handle = NULL;
        } else if (!strcmp(api, "mongoc_collection_find_with_opts")) {
            bson_t filter;
            subdoc(req, "filter", &filter);
            mongoc_collection_t *coll =
                mongoc_client_get_collection(*handle, text(req, "database"), text(req, "collection"));
            ok = drain(mongoc_collection_find_with_opts(coll, &filter, NULL, NULL), out, &error);
            mongoc_collection_destroy(coll);
            bson_destroy(&filter);
        } else exit(2);
    }
    BSON_APPEND_BOOL(out, "success", ok);
    if (!ok) BSON_APPEND_INT32(out, "error", (int32_t)error.code);
}

static void append_context_error(mongocrypt_ctx_t *ctx, bson_t *out) {
    bson_t error;
    mongocrypt_status_t *status = mongocrypt_status_new();
    if (!status || mongocrypt_ctx_status(ctx, status)) exit(2);
    BSON_APPEND_DOCUMENT_BEGIN(out, "error", &error);
    BSON_APPEND_INT32(&error, "type", mongocrypt_status_type(status));
    BSON_APPEND_UTF8(&error, "message", mongocrypt_status_message(status, NULL));
    bson_append_document_end(out, &error);
    mongocrypt_status_destroy(status);
}

static mongocrypt_binary_t *context_input(const bson_t *doc) {
    mongocrypt_binary_t *input = mongocrypt_binary_new_from_data((uint8_t *)bson_get_data(doc), doc->len);
    if (!input) exit(2);
    return input;
}

static void append_pending(mongocrypt_ctx_t *ctx, bson_t *out) {
    mongocrypt_kms_ctx_t *pending = mongocrypt_ctx_next_kms_ctx(ctx);
    if (pending) {
        const char *endpoint = NULL;
        uint32_t length = 0;
        const char *name = mongocrypt_kms_ctx_get_kms_provider(pending, &length);
        if (name) BSON_APPEND_UTF8(out, "provider", name);
        BSON_APPEND_INT32(out, "providerLength", (int32_t)length);
        if (mongocrypt_kms_ctx_endpoint(pending, &endpoint) && endpoint) BSON_APPEND_UTF8(out, "endpoint", endpoint);
        BSON_APPEND_INT64(out, "needed", mongocrypt_kms_ctx_bytes_needed(pending));
        BSON_APPEND_BOOL(out, "more", mongocrypt_ctx_next_kms_ctx(ctx) != NULL);
    }
}

/* Observe only the pending provider. Never obtain its message or service a KMS context. */
static void classify_provider(const bson_t *req, bson_t *out) {
    bson_t providers, master;
    mongocrypt_t *crypt = mongocrypt_new();
    mongocrypt_binary_t *configuration, *input;
    mongocrypt_ctx_t *ctx;
    bool ok;

    subdoc(req, "providers", &providers);
    subdoc(req, "master", &master);
    configuration = context_input(&providers);
    input = context_input(&master);
    if (!crypt || !mongocrypt_setopt_kms_providers(crypt, configuration) || !mongocrypt_init(crypt)) exit(2);
    ctx = mongocrypt_ctx_new(crypt);
    if (!ctx || !mongocrypt_ctx_setopt_key_encryption_key(ctx, input)) exit(2);
    ok = mongocrypt_ctx_datakey_init(ctx);
    BSON_APPEND_BOOL(out, "success", ok);
    BSON_APPEND_INT32(out, "state", mongocrypt_ctx_state(ctx));
    if (!ok) {
        append_context_error(ctx, out);
    } else if (mongocrypt_ctx_state(ctx) == MONGOCRYPT_CTX_NEED_KMS) {
        append_pending(ctx, out);
    }
    mongocrypt_ctx_destroy(ctx);
    mongocrypt_binary_destroy(input);
    mongocrypt_binary_destroy(configuration);
    mongocrypt_destroy(crypt);
    bson_destroy(&master);
    bson_destroy(&providers);
}

/* Ask for one explicit-encryption lookup. Supply a pinned fixture or no
 * result at all, never an observed reply. Stop before servicing any KMS. */
static void explicit_lookup(const bson_t *req, bson_t *out) {
    bson_t providers, message;
    mongocrypt_t *crypt = mongocrypt_new();
    subdoc(req, "providers", &providers);
    mongocrypt_binary_t *config = context_input(&providers);
    if (!crypt || !mongocrypt_setopt_kms_providers(crypt, config) || !mongocrypt_init(crypt)) exit(2);
    mongocrypt_ctx_t *ctx = mongocrypt_ctx_new(crypt);
    if (!ctx || !mongocrypt_ctx_setopt_algorithm(ctx, text(req, "algorithm"), -1) ||
        bson_has_field(req, "alias") == bson_has_field(req, "id")) exit(2);
    if (bson_has_field(req, "alias")) {
        bson_t alias;
        subdoc(req, "alias", &alias);
        mongocrypt_binary_t *binary = context_input(&alias);
        if (!mongocrypt_ctx_setopt_key_alt_name(ctx, binary)) exit(2);
        mongocrypt_binary_destroy(binary);
        bson_destroy(&alias);
    } else {
        bson_iter_t it;
        const bson_value_t *id = argument(&it, req, "id");
        if (id->value_type != BSON_TYPE_BINARY || id->value.v_binary.subtype != BSON_SUBTYPE_UUID ||
            id->value.v_binary.data_len != 16) exit(2);
        mongocrypt_binary_t *binary = mongocrypt_binary_new_from_data(id->value.v_binary.data, 16);
        if (!binary || !mongocrypt_ctx_setopt_key_id(ctx, binary)) exit(2);
        mongocrypt_binary_destroy(binary);
    }
    subdoc(req, "message", &message);
    mongocrypt_binary_t *input = context_input(&message);
    bool ok = mongocrypt_ctx_explicit_encrypt_init(ctx, input);
    BSON_APPEND_INT32(out, "initialState", mongocrypt_ctx_state(ctx));
    if (ok && mongocrypt_ctx_state(ctx) == MONGOCRYPT_CTX_NEED_MONGO_KEYS) {
        mongocrypt_binary_t *op = mongocrypt_binary_new();
        bson_t filter;
        if (!op || !mongocrypt_ctx_mongo_op(ctx, op) ||
            !bson_init_static(&filter, mongocrypt_binary_data(op), mongocrypt_binary_len(op))) exit(2);
        BSON_APPEND_DOCUMENT(out, "filter", &filter);
        bson_destroy(&filter);
        mongocrypt_binary_destroy(op);
        if (bson_has_field(req, "key")) {
            bson_t key;
            subdoc(req, "key", &key);
            mongocrypt_binary_t *fixture = context_input(&key);
            ok = mongocrypt_ctx_mongo_feed(ctx, fixture);
            mongocrypt_binary_destroy(fixture);
            bson_destroy(&key);
        }
        if (ok) ok = mongocrypt_ctx_mongo_done(ctx);
    }
    BSON_APPEND_BOOL(out, "success", ok);
    BSON_APPEND_INT32(out, "state", mongocrypt_ctx_state(ctx));
    if (!ok) append_context_error(ctx, out);
    else if (mongocrypt_ctx_state(ctx) == MONGOCRYPT_CTX_NEED_KMS) append_pending(ctx, out);
    mongocrypt_ctx_destroy(ctx);
    mongocrypt_binary_destroy(input);
    mongocrypt_binary_destroy(config);
    mongocrypt_destroy(crypt);
    bson_destroy(&message);
    bson_destroy(&providers);
}

/* No client handle and no state-machine loop. Never dispatch the input,
 * obtain collection metadata, issue a key request or connect to an analyzer. */
static void classify_command(const bson_t *req, bson_t *out) {
    bson_t command, result;
    uint8_t key[96] = {0};
    mongocrypt_t *crypt = mongocrypt_new();
    mongocrypt_binary_t *local = mongocrypt_binary_new_from_data(key, sizeof key);
    mongocrypt_binary_t *input, *output;
    mongocrypt_ctx_t *ctx;
    bool ok;

    subdoc(req, "contextInput", &command);
    if (strcmp(text(req, "database"), "default") || !crypt || !local ||
        !mongocrypt_setopt_kms_provider_local(crypt, local) || !mongocrypt_init(crypt)) exit(2);
    BSON_APPEND_BOOL(out, "shared", mongocrypt_crypt_shared_lib_version(crypt) != 0);
    input = context_input(&command);
    ctx = mongocrypt_ctx_new(crypt);
    if (!input || !ctx) exit(2);
    ok = mongocrypt_ctx_encrypt_init(ctx, text(req, "database"), -1, input);
    BSON_APPEND_BOOL(out, "success", ok);
    BSON_APPEND_INT32(out, "state", mongocrypt_ctx_state(ctx));
    if (!ok) {
        append_context_error(ctx, out);
    } else if (mongocrypt_ctx_state(ctx) == MONGOCRYPT_CTX_READY) {
        output = mongocrypt_binary_new();
        if (!output) exit(2);
        ok = mongocrypt_ctx_finalize(ctx, output);
        BSON_APPEND_BOOL(out, "finalized", ok);
        BSON_APPEND_INT32(out, "terminal", mongocrypt_ctx_state(ctx));
        if (ok) {
            if (!bson_init_static(&result, mongocrypt_binary_data(output), mongocrypt_binary_len(output))) exit(2);
            BSON_APPEND_DOCUMENT(out, "output", &result);
            bson_destroy(&result);
        }
        mongocrypt_binary_destroy(output);
    }
    mongocrypt_ctx_destroy(ctx);
    mongocrypt_binary_destroy(input);
    mongocrypt_binary_destroy(local);
    mongocrypt_destroy(crypt);
    bson_destroy(&command);
}

static void invoke_queryable(mongoc_client_t *client, mongoc_client_t *vault, const bson_t *req, bson_t *out) {
    const char *api = text(req, "api");
    bson_error_t error = {0};
    bool ok = true;
    if (!automatic && !strcmp(api, "mongoc_client_get_crypt_shared_version")) {
        BSON_APPEND_BOOL(out, "loaded", mongoc_client_get_crypt_shared_version(client) != NULL);
    } else if (!automatic && !strcmp(api, "mongoc_usleep_default_impl")) {
        if (integer(req, "usec") != 50000) exit(2);
        mongoc_usleep_default_impl(50000, NULL);
    } else if (!automatic) {
        if (strcmp(api, "mongoc_auto_encryption_opts_new") || !options_closed()) exit(2);
        automatic = mongoc_auto_encryption_opts_new();
        ok = automatic != NULL;
    } else if (!strcmp(api, "mongoc_auto_encryption_opts_set_keyvault_namespace")) {
        mongoc_auto_encryption_opts_set_keyvault_namespace(automatic, text(req, "database"), text(req, "collection"));
    } else if (!strcmp(api, "mongoc_auto_encryption_opts_set_kms_providers")) {
        providers_option(req);
    } else if (!strcmp(api, "mongoc_auto_encryption_opts_set_keyvault_client")) {
        if (!vault || client == vault || integer(req, "slot") != 1) exit(2);
        mongoc_auto_encryption_opts_set_keyvault_client(automatic, vault);
    } else if (!strcmp(api, "mongoc_auto_encryption_opts_set_keyvault_client_pool")) {
        if (!key_pool) exit(2);
        mongoc_auto_encryption_opts_set_keyvault_client_pool(automatic, key_pool);
    } else if (!strcmp(api, "mongoc_auto_encryption_opts_set_key_expiration")) {
        int32_t expiry = integer(req, "keyExpirationMS");
        if (expiry < 0) exit(2);
        mongoc_auto_encryption_opts_set_key_expiration(automatic, (uint64_t)expiry);
    } else if (!strcmp(api, "mongoc_auto_encryption_opts_set_tls_opts")) {
        empty_tls(req);
    } else if (!strcmp(api, "mongoc_auto_encryption_opts_set_kms_credential_provider_callback")) {
        install_provider(req);
    } else if (!strcmp(api, "mongoc_auto_encryption_opts_set_extra")) {
        bson_t extra;
        bson_iter_t it;
        subdoc(req, "extra", &extra);
        if (!bson_iter_init_find(&it, &extra, "mongocryptdBypassSpawn") || !BSON_ITER_HOLDS_BOOL(&it) ||
            !bson_iter_bool(&it)) exit(2);
        if (bson_count_keys(&extra) != 1) {
            if (bson_count_keys(&extra) != 2) exit(2);
            if (bson_iter_init_find(&it, &extra, "cryptSharedLibRequired")) {
                if (!BSON_ITER_HOLDS_BOOL(&it) &&
                    (!BSON_ITER_HOLDS_UTF8(&it) || strcmp(bson_iter_utf8(&it, NULL), "true"))) exit(2);
            } else {
                /* Only the wrong-type sentinel is allowed. Never accept a library path. */
                if (!bson_iter_init_find(&it, &extra, "cryptSharedLibPath") ||
                    !BSON_ITER_HOLDS_INT32(&it) || bson_iter_int32(&it) != 1) exit(2);
            }
        }
        mongoc_auto_encryption_opts_set_extra(automatic, &extra);
        bson_destroy(&extra);
    } else if (!strcmp(api, "mongoc_auto_encryption_opts_set_bypass_query_analysis")) {
        bson_iter_t it;
        if (!bson_iter_init_find(&it, req, "bypassQueryAnalysis") || !BSON_ITER_HOLDS_BOOL(&it) ||
            !bson_iter_bool(&it)) exit(2);
        mongoc_auto_encryption_opts_set_bypass_query_analysis(automatic, true);
        bypass = true;
    } else if (!strcmp(api, "mongoc_auto_encryption_opts_set_bypass_auto_encryption")) {
        bson_iter_t it;
        if (!bson_iter_init_find(&it, req, "bypassAutoEncryption") || !BSON_ITER_HOLDS_BOOL(&it) ||
            !bson_iter_bool(&it)) exit(2);
        mongoc_auto_encryption_opts_set_bypass_auto_encryption(automatic, true);
        bypass = true;
    } else if (!strcmp(api, "mongoc_auto_encryption_opts_set_schema_map")) {
        bson_t fields;
        subdoc(req, "schemaMap", &fields);
        mongoc_auto_encryption_opts_set_schema_map(automatic, &fields);
        bson_destroy(&fields);
    } else if (!strcmp(api, "mongoc_auto_encryption_opts_set_encrypted_fields_map")) {
        bson_t fields;
        subdoc(req, "encryptedFieldsMap", &fields);
        mongoc_auto_encryption_opts_set_encrypted_fields_map(automatic, &fields);
        bson_destroy(&fields);
    } else if (!strcmp(api, "mongoc_client_enable_auto_encryption") && bypass) {
        ok = mongoc_client_enable_auto_encryption(client, automatic, &error);
    } else if (!strcmp(api, "mongoc_client_pool_enable_auto_encryption") && bypass && application_pool) {
        ok = mongoc_client_pool_enable_auto_encryption(application_pool, automatic, &error);
    } else if (!strcmp(api, "mongoc_auto_encryption_opts_destroy")) {
        mongoc_auto_encryption_opts_destroy(automatic);
        automatic = NULL;
        bypass = false;
    } else {
        exit(2);
    }
    BSON_APPEND_BOOL(out, "success", ok);
    if (!ok) {
        BSON_APPEND_INT32(out, "error", (int32_t)error.code);
        BSON_APPEND_BOOL(out, "invalidArg", error.domain == MONGOC_ERROR_CLIENT &&
                                           error.code == MONGOC_ERROR_CLIENT_INVALID_ENCRYPTION_ARG);
        BSON_APPEND_BOOL(out, "invalidState", error.domain == MONGOC_ERROR_CLIENT &&
                                             error.code == MONGOC_ERROR_CLIENT_INVALID_ENCRYPTION_STATE);
        if (bson_has_field(req, "observeShared")) {
            BSON_APPEND_BOOL(out, "sharedMissing",
                             error.domain == MONGOC_ERROR_CLIENT_SIDE_ENCRYPTION &&
                             error.code == MONGOC_ERROR_CLIENT_INVALID_ENCRYPTION_STATE);
        }
        if (bson_has_field(req, "observeVaultName")) {
            BSON_APPEND_BOOL(out, "invalidNamespace", error.domain == MONGOC_ERROR_NAMESPACE &&
                             error.code == MONGOC_ERROR_NAMESPACE_INVALID);
        }
        BSON_APPEND_UTF8(out, "message", error.message);
    }
}

static void key_names(const bson_t *req) {
    char *names[8];
    uint32_t count = 0;
    bson_iter_t it, list;
    if (!bson_iter_init_find(&it, req, "keyAltNames") || !BSON_ITER_HOLDS_ARRAY(&it) ||
        !bson_iter_recurse(&it, &list)) exit(2);
    while (bson_iter_next(&list)) {
        if (!BSON_ITER_HOLDS_UTF8(&list) || count == sizeof names / sizeof *names) exit(2);
        names[count++] = bson_iter_dup_utf8(&list, NULL);
    }
    mongoc_client_encryption_datakey_opts_set_keyaltnames(datakey, names, count);
    for (uint32_t i = 0; i < count; i++) bson_free(names[i]);
}

static const bson_value_t *uuid(const bson_t *req, bson_iter_t *it) {
    if (!bson_iter_init_find(it, req, "id") || !BSON_ITER_HOLDS_BINARY(it)) exit(2);
    const bson_value_t *id = bson_iter_value(it);
    if (id->value.v_binary.subtype != BSON_SUBTYPE_UUID || id->value.v_binary.data_len != 16) exit(2);
    return id;
}

static bool key_command(const char *method, const bson_t *req, bson_t *out, bson_error_t *error) {
    bson_iter_t it;
    bson_t reply;
    bool ok;
    if (!strcmp(method, "get_key")) {
        ok = mongoc_client_encryption_get_key(encryption, uuid(req, &it), &reply, error);
    } else if (!strcmp(method, "get_key_by_alt_name")) {
        ok = mongoc_client_encryption_get_key_by_alt_name(encryption, text(req, "keyAltName"), &reply, error);
    } else if (!strcmp(method, "add_key_alt_name")) {
        ok = mongoc_client_encryption_add_key_alt_name(encryption, uuid(req, &it), text(req, "keyAltName"), &reply, error);
    } else if (!strcmp(method, "remove_key_alt_name")) {
        ok = mongoc_client_encryption_remove_key_alt_name(encryption, uuid(req, &it), text(req, "keyAltName"), &reply, error);
    } else if (!strcmp(method, "delete_key")) {
        ok = mongoc_client_encryption_delete_key(encryption, uuid(req, &it), &reply, error);
    } else {
        exit(2);
    }
    BSON_APPEND_DOCUMENT(out, "reply", &reply);
    bson_destroy(&reply);
    return ok;
}

static int64_t long_argument(const bson_t *req, const char *name) {
    bson_iter_t it;
    if (!bson_iter_init_find(&it, req, name) || !BSON_ITER_HOLDS_INT64(&it)) exit(2);
    return bson_iter_int64(&it);
}

static void range_option(const char *method, const bson_t *req) {
    bson_iter_t it;
    if (!range_opts) {
        if (strcmp(method, "encrypt_range_opts_new")) exit(2);
        range_opts = mongoc_client_encryption_encrypt_range_opts_new();
        if (!range_opts) exit(2);
    } else if (!strcmp(method, "encrypt_range_opts_set_sparsity")) {
        mongoc_client_encryption_encrypt_range_opts_set_sparsity(range_opts, long_argument(req, "sparsity"));
    } else if (!strcmp(method, "encrypt_range_opts_set_trim_factor")) {
        mongoc_client_encryption_encrypt_range_opts_set_trim_factor(range_opts, integer(req, "trimFactor"));
    } else if (!strcmp(method, "encrypt_range_opts_set_precision")) {
        mongoc_client_encryption_encrypt_range_opts_set_precision(range_opts, integer(req, "precision"));
    } else if (!strcmp(method, "encrypt_range_opts_set_min")) {
        mongoc_client_encryption_encrypt_range_opts_set_min(range_opts, argument(&it, req, "min"));
    } else if (!strcmp(method, "encrypt_range_opts_set_max")) {
        mongoc_client_encryption_encrypt_range_opts_set_max(range_opts, argument(&it, req, "max"));
    } else if (!strcmp(method, "encrypt_opts_set_range_opts")) {
        mongoc_client_encryption_encrypt_opts_set_range_opts(encrypt_opts, range_opts);
    } else if (!strcmp(method, "encrypt_range_opts_destroy")) {
        mongoc_client_encryption_encrypt_range_opts_destroy(range_opts);
        range_opts = NULL;
    } else {
        exit(2);
    }
}

static bool explicit_operation(const char *method, const bson_t *req, bson_t *out, bson_error_t *error) {
    bson_iter_t it;
    bson_value_t value = {0};
    bool ok;
    if (!strcmp(method, "decrypt") && !encrypt_opts) {
        ok = mongoc_client_encryption_decrypt(encryption, argument(&it, req, "value"), &value, error);
    } else if (!strcmp(method, "encrypt") && encrypt_opts) {
        ok = mongoc_client_encryption_encrypt(encryption, argument(&it, req, "value"), encrypt_opts, &value, error);
    } else if (!strcmp(method, "encrypt_opts_new") && !encrypt_opts) {
        encrypt_opts = mongoc_client_encryption_encrypt_opts_new();
        return encrypt_opts != NULL;
    } else if (!encrypt_opts) {
        exit(2);
    } else if (!strcmp(method, "encrypt_expression")) {
        bson_t input, output;
        subdoc(req, "expression", &input);
        ok = mongoc_client_encryption_encrypt_expression(encryption, &input, encrypt_opts, &output, error);
        if (ok) BSON_APPEND_DOCUMENT(out, "value", &output);
        bson_destroy(&input);
        bson_destroy(&output);
        return ok;
    } else if (range_opts || !strcmp(method, "encrypt_range_opts_new")) {
        range_option(method, req);
        return true;
    } else if (!strcmp(method, "encrypt_opts_set_keyid")) {
        mongoc_client_encryption_encrypt_opts_set_keyid(encrypt_opts, uuid(req, &it));
        return true;
    } else if (!strcmp(method, "encrypt_opts_set_contention_factor")) {
        mongoc_client_encryption_encrypt_opts_set_contention_factor(encrypt_opts, long_argument(req, "contention"));
        return true;
    } else if (!strcmp(method, "encrypt_opts_set_query_type")) {
        mongoc_client_encryption_encrypt_opts_set_query_type(encrypt_opts, text(req, "queryType"));
        return true;
    } else if (!strcmp(method, "encrypt_opts_set_algorithm")) {
        mongoc_client_encryption_encrypt_opts_set_algorithm(encrypt_opts, text(req, "algorithm"));
        return true;
    } else if (!strcmp(method, "encrypt_opts_set_keyaltname")) {
        mongoc_client_encryption_encrypt_opts_set_keyaltname(encrypt_opts, text(req, "keyAltName"));
        return true;
    } else if (!strcmp(method, "encrypt_opts_destroy")) {
        mongoc_client_encryption_encrypt_opts_destroy(encrypt_opts);
        encrypt_opts = NULL;
        return true;
    } else {
        exit(2);
    }
    if (ok && bson_has_field(req, "observePayloadSize")) {
        if (strcmp(method, "encrypt") || value.value_type != BSON_TYPE_BINARY ||
            value.value.v_binary.data_len > INT32_MAX) exit(2);
        BSON_APPEND_INT32(out, "payloadSize", (int32_t)value.value.v_binary.data_len);
        BSON_APPEND_INT32(out, "subtype", (int32_t)value.value.v_binary.subtype);
    } else if (ok) {
        BSON_APPEND_VALUE(out, "value", &value);
    }
    bson_value_destroy(&value);
    return ok;
}

static bool rewrap_operation(const char *method, const bson_t *req, bson_t *out, bson_error_t *error) {
    if (!rewrap) {
        if (strcmp(method, "rewrap_many_datakey_result_new")) exit(2);
        rewrap = mongoc_client_encryption_rewrap_many_datakey_result_new();
        return rewrap != NULL;
    }
    if (!strcmp(method, "rewrap_many_datakey")) {
        const char *provider = bson_has_field(req, "provider") ? text(req, "provider") : NULL;
        bson_t filter, master;
        const bson_t *target = NULL;
        subdoc(req, "filter", &filter);
        if (connection.rotating) {
            if (!connection.cloud || !provider || strcmp(provider, connection.cloud) ||
                !connection.installed || !connection.calls || !bson_empty(&filter) ||
                !bson_has_field(req, "observeConnection")) exit(2);
            subdoc(req, "masterKey", &master);
            const char *address = !strcmp(provider, "azure") ? "keyVaultEndpoint" : "endpoint";
            if (strcmp(text(&master, address), "127.0.0.1:1")) exit(2);
            if (!strcmp(provider, "aws")) check_aws_master(&master);
            else if (!strcmp(provider, "azure") || !strcmp(provider, "gcp")) check_token_master(&master);
            else exit(2);
            target = &master;
        } else if (!provider && bson_has_field(req, "missingProvider") && bson_empty(&filter)) {
            subdoc(req, "masterKey", &master);
            if (!bson_empty(&master)) exit(2);
            target = &master;
        } else if (bson_has_field(req, "masterKey") || (provider && !local_name(provider))) {
            exit(2);
        }
        if (bson_has_field(req, "observeCryptVersion")) {
            BSON_APPEND_UTF8(out, "cryptVersion", mongocrypt_version(NULL));
        }
        bool ok = mongoc_client_encryption_rewrap_many_datakey(encryption, &filter, provider, target, rewrap, error);
        if (bson_has_field(req, "missingProvider")) {
            BSON_APPEND_BOOL(out, "invalidEncryptionArgument", error->domain == MONGOC_ERROR_CLIENT &&
                             error->code == MONGOC_ERROR_CLIENT_INVALID_ENCRYPTION_ARG);
            BSON_APPEND_BOOL(out, "missingProvider", strstr(error->message, "expected 'provider' to be set") != NULL);
        }
        if (target) bson_destroy(&master);
        bson_destroy(&filter);
        return ok;
    }
    if (!strcmp(method, "rewrap_many_datakey_result_get_bulk_write_result")) {
        const bson_t *reply = mongoc_client_encryption_rewrap_many_datakey_result_get_bulk_write_result(rewrap);
        if (reply) BSON_APPEND_DOCUMENT(out, "reply", reply);
        return true;
    }
    if (!strcmp(method, "rewrap_many_datakey_result_destroy")) {
        mongoc_client_encryption_rewrap_many_datakey_result_destroy(rewrap);
        rewrap = NULL;
        return true;
    }
    exit(2);
}

static bool create_encrypted(mongoc_client_t *client, const bson_t *req, bson_t *out, bson_error_t *error) {
    const char *provider = text(req, "provider");
    bson_iter_t it;
    if (!local_name(provider) || !bson_iter_init_find(&it, req, "returnOptions") || !BSON_ITER_HOLDS_BOOL(&it)) exit(2);
    bool return_options = bson_iter_bool(&it);
    bson_t in, options_out;
    subdoc(req, "opts", &in);
    mongoc_database_t *db = mongoc_client_get_database(client, text(req, "database"));
    mongoc_collection_t *coll = mongoc_client_encryption_create_encrypted_collection(
        encryption, db, text(req, "collection"), &in, return_options ? &options_out : NULL, provider, NULL, error);
    BSON_APPEND_DOCUMENT(out, "input", &in);
    if (return_options) {
        BSON_APPEND_DOCUMENT(out, "output", &options_out);
        bson_destroy(&options_out);
    }
    bool ok = coll != NULL;
    if (ok) {
        BSON_APPEND_UTF8(out, "name", mongoc_collection_get_name(coll));
        mongoc_collection_destroy(coll);
    } else {
        BSON_APPEND_BOOL(out, "serverError", error->domain == MONGOC_ERROR_SERVER);
        BSON_APPEND_BOOL(out, "invalidArgument", error->domain == MONGOC_ERROR_COMMAND &&
                         error->code == MONGOC_ERROR_COMMAND_INVALID_ARG);
        BSON_APPEND_UTF8(out, "message", error->message);
    }
    mongoc_database_destroy(db);
    bson_destroy(&in);
    return ok;
}

static void invoke_selected(mongoc_client_t *client, mongoc_client_t *vault, void *monitor,
                            const bson_t *req, bson_t *out) {
    if (!strcmp(text(req, "api"), "mongocrypt_ctx_explicit_encrypt_init")) {
        if (bson_has_field(req, "command") || !bson_has_field(req, "queryable") || !vault_closed()) exit(2);
        explicit_lookup(req, out);
        return;
    }
    if (!strcmp(text(req, "api"), "mongocrypt_ctx_datakey_init")) {
        if (bson_has_field(req, "command") || !bson_has_field(req, "queryable") || !vault_closed()) exit(2);
        classify_provider(req, out);
        return;
    }
    if (!strcmp(text(req, "api"), "mongocrypt_ctx_encrypt_init")) {
        if (bson_has_field(req, "command") || !bson_has_field(req, "queryable") || !vault_closed()) exit(2);
        classify_command(req, out);
        return;
    }
    if (connection.constructor_only) {
        const char *action = text(req, "api");
        if (strcmp(action, "mongoc_client_encryption_new") &&
            strcmp(action, "mongoc_client_encryption_opts_destroy") &&
            strcmp(action, "mongoc_client_encryption_destroy")) exit(2);
    }
    if (bson_has_field(req, "connectOption")) {
        connect_option(req, out);
        return;
    }
    if (bson_has_field(req, "qePool") && bson_has_field(req, "queryable")) {
        pool_operation(client, monitor, req, out);
        return;
    }
    if (bson_has_field(req, "queryable")) {
        invoke_queryable(client, vault, req, out);
        return;
    }
    const char prefix[] = "mongoc_client_encryption_";
    const char *api = text(req, "api");
    if (!strcmp(api, "mongoc_usleep_default_impl")) {
        int32_t usec = integer(req, "usec");
        if (!encryption || options || datakey || encrypt_opts || rewrap || usec != 50000) exit(2);
        mongoc_usleep_default_impl(usec, NULL);
        BSON_APPEND_BOOL(out, "success", true);
        return;
    }
    if (strncmp(api, prefix, sizeof prefix - 1)) exit(2);
    const char *method = api + sizeof prefix - 1;
    bson_error_t error = {0};
    bool ok = true;
    if (!strcmp(method, "opts_new") && vault_closed()) {
        options = mongoc_client_encryption_opts_new();
        ok = options != NULL;
    } else if (!strcmp(method, "opts_destroy") && options) {
        mongoc_client_encryption_opts_destroy(options);
        options = NULL;
    } else if (options && !encryption) {
        if (!strcmp(method, "opts_set_keyvault_client")) {
            mongoc_client_encryption_opts_set_keyvault_client(options, client);
        } else if (!strcmp(method, "opts_set_keyvault_namespace")) {
            mongoc_client_encryption_opts_set_keyvault_namespace(options, text(req, "database"), text(req, "collection"));
        } else if (!strcmp(method, "opts_set_kms_providers")) {
            if (bson_has_field(req, "constructorOnly")) constructor_providers(req);
            else if (bson_has_field(req, "declineAWS")) declined_aws(req);
            else if (bson_has_field(req, "declineToken")) declined_token(req);
            else providers_option(req);
        } else if (!strcmp(method, "opts_set_kms_credential_provider_callback")) {
            install_provider(req);
        } else if (!strcmp(method, "opts_set_tls_opts")) {
            empty_tls(req);
        } else if (!strcmp(method, "opts_set_key_expiration")) {
            int32_t ms = integer(req, "keyExpirationMS");
            if (ms < 0) exit(2);
            mongoc_client_encryption_opts_set_key_expiration(options, (uint64_t) ms);
        } else if (!strcmp(method, "new")) {
            encryption = mongoc_client_encryption_new(options, &error);
            ok = encryption != NULL;
            if (!ok && bson_has_field(req, "observeConstructorError")) {
                if (bson_has_field(req, "observeVaultName")) {
                    BSON_APPEND_BOOL(out, "invalidNamespace", error.domain == MONGOC_ERROR_NAMESPACE &&
                                     error.code == MONGOC_ERROR_NAMESPACE_INVALID);
                }
                BSON_APPEND_BOOL(out, "invalidEncryptionArgument", error.domain == MONGOC_ERROR_CLIENT &&
                                 error.code == MONGOC_ERROR_CLIENT_INVALID_ENCRYPTION_ARG);
                BSON_APPEND_UTF8(out, "message", error.message);
            }
        } else {
            exit(2);
        }
    } else if (!encryption || options) {
        exit(2);
    } else if (rewrap || (!datakey && !encrypt_opts && !strcmp(method, "rewrap_many_datakey_result_new"))) {
        ok = rewrap_operation(method, req, out, &error);
    } else if (encrypt_opts || (!datakey && (!strcmp(method, "encrypt_opts_new") || !strcmp(method, "decrypt")))) {
        ok = explicit_operation(method, req, out, &error);
    } else if (!strcmp(method, "datakey_opts_new") && !datakey && !connection.rotating) {
        datakey = mongoc_client_encryption_datakey_opts_new();
        ok = datakey != NULL;
    } else if (datakey) {
        if (!strcmp(method, "datakey_opts_set_masterkey")) {
            bson_t master;
            subdoc(req, "masterKey", &master);
            if (connection.cloud) {
                if (!strncmp(connection.cloud, "aws", 3)) check_aws_master(&master);
                else check_token_master(&master);
            }
            else if (connection.configured && (bson_count_keys(&master) != 1 || strcmp(text(&master, "keyId"), "1"))) exit(2);
            mongoc_client_encryption_datakey_opts_set_masterkey(datakey, &master);
            bson_destroy(&master);
        } else if (!strcmp(method, "datakey_opts_set_keyaltnames")) {
            key_names(req);
        } else if (!strcmp(method, "datakey_opts_set_keymaterial")) {
            bson_iter_t it;
            const bson_value_t *value = argument(&it, req, "keyMaterial");
            if (value->value_type != BSON_TYPE_BINARY || value->value.v_binary.subtype != BSON_SUBTYPE_BINARY) exit(2);
            mongoc_client_encryption_datakey_opts_set_keymaterial(datakey, value->value.v_binary.data,
                                                                  value->value.v_binary.data_len);
        } else if (!strcmp(method, "create_datakey")) {
            const char *label = text(req, "provider");
            if (connection.cloud) {
                if (!connection.cloud_master || !connection.calls || strcmp(label, connection.cloud) ||
                    !bson_has_field(req, "observeConnection")) exit(2);
            } else if (connection.configured ? strcmp(label, "kmip") != 0 : !local_name(label)) exit(2);
            bson_value_t id = {0};
            ok = mongoc_client_encryption_create_datakey(encryption, label, datakey, &id, &error);
            if (ok) BSON_APPEND_VALUE(out, "id", &id);
            bson_value_destroy(&id);
        } else if (!strcmp(method, "datakey_opts_destroy")) {
            mongoc_client_encryption_datakey_opts_destroy(datakey);
            datakey = NULL;
        } else {
            exit(2);
        }
    } else if (!strcmp(method, "get_crypt_shared_version")) {
        BSON_APPEND_BOOL(out, "loaded", mongoc_client_encryption_get_crypt_shared_version(encryption) != NULL);
    } else if (!strcmp(method, "create_encrypted_collection")) {
        ok = create_encrypted(client, req, out, &error);
    } else if (!strcmp(method, "get_keys")) {
        mongoc_cursor_t *cursor = mongoc_client_encryption_get_keys(encryption, &error);
        ok = cursor && drain(cursor, out, &error);
    } else if (!strcmp(method, "destroy")) {
        mongoc_client_encryption_destroy(encryption);
        encryption = NULL;
    } else {
        ok = key_command(method, req, out, &error);
    }
    BSON_APPEND_BOOL(out, "success", ok);
    if (!ok) {
        BSON_APPEND_INT32(out, "error", (int32_t) error.code);
        BSON_APPEND_BOOL(out, "clientEncryptionError", error.domain == MONGOC_ERROR_CLIENT_SIDE_ENCRYPTION);
        if (bson_has_field(req, "observeEncryptionError")) BSON_APPEND_UTF8(out, "message", error.message);
        if (bson_has_field(req, "observeConnection")) {
            BSON_APPEND_BOOL(out, "streamConnect", error.domain == MONGOC_ERROR_STREAM &&
                                                   error.code == MONGOC_ERROR_STREAM_CONNECT);
        }
    }
}

void invoke_vault(mongoc_client_t *client, mongoc_client_t *vault, void *monitor, const bson_t *req, bson_t *out) {
    if (!bson_has_field(req, "secondEncryption")) {
        invoke_selected(client, vault, monitor, req, out);
        return;
    }
    /* Keep both handles alive across rewrap. Only the second uses the new vault client.
     * Each sequence releases its temporary options and result before switching handles. */
    if (!client || client != vault || !encryption || !bson_has_field(req, "vault") ||
        bson_has_field(req, "queryable") || integer(req, "clientSlot") != 1) exit(2);
    mongoc_client_encryption_t *first = encryption;
    encryption = second_encryption;
    second_encryption = NULL;
    invoke_selected(client, vault, monitor, req, out);
    second_encryption = encryption;
    encryption = first;
}
