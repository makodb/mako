/* Exercise the public automatic path with an explicitly unencrypted test schema.
 * The local analysis peer accepts only these fixed, non-sensitive document shapes. */
#include "driver.h"
#include <stdlib.h>
#include <string.h>

static int32_t count_field(const bson_t *doc, const char *key, int32_t max) {
    bson_iter_t it;
    if (!bson_iter_init_find(&it, doc, key) || !BSON_ITER_HOLDS_INT32(&it)) exit(2);
    const int32_t n = bson_iter_int32(&it);
    if (n < 1 || n > max) exit(2);
    return n;
}

void observe_spawn_options(mongoc_auto_encryption_opts_t *opts, const char *mode, bson_t *extra);

static bool configure(mongoc_client_t *client, const bson_t *req, bson_error_t *error) {
    const int32_t port = count_field(req, "analysisPort", 65535);
    mongoc_auto_encryption_opts_t *opts = mongoc_auto_encryption_opts_new();
    bson_t providers = BSON_INITIALIZER, local, schemas = BSON_INITIALIZER, schema, extra = BSON_INITIALIZER;
    /* The local provider is required at construction. The schema has no key references. */
    const uint8_t fixture[96] = {0};
    BSON_APPEND_DOCUMENT_BEGIN(&providers, "local", &local);
    BSON_APPEND_BINARY(&local, "key", BSON_SUBTYPE_BINARY, fixture, sizeof fixture);
    bson_append_document_end(&providers, &local);
    BSON_APPEND_DOCUMENT_BEGIN(&schemas, "batches.docs", &schema);
    BSON_APPEND_UTF8(&schema, "bsonType", "object");
    bson_append_document_end(&schemas, &schema);
    mongoc_auto_encryption_opts_set_keyvault_namespace(opts, "batches", "keys");
    mongoc_auto_encryption_opts_set_kms_providers(opts, &providers);
    mongoc_auto_encryption_opts_set_schema_map(opts, &schemas);
    char *uri = bson_strdup_printf("mongodb://127.0.0.1:%d/?serverSelectionTimeoutMS=2500", (int)port);
    BSON_APPEND_UTF8(&extra, "mongocryptdURI", uri);
    if (bson_has_field(req, "processCase")) observe_spawn_options(opts, text(req, "processCase"), &extra);
    else BSON_APPEND_BOOL(&extra, "mongocryptdBypassSpawn", true);
    mongoc_auto_encryption_opts_set_extra(opts, &extra);
    bool enabled = mongoc_client_enable_auto_encryption(client, opts, error);
    bson_free(uri);
    bson_destroy(&providers);
    bson_destroy(&schemas);
    bson_destroy(&extra);
    mongoc_auto_encryption_opts_destroy(opts);
    return enabled;
}

void automatic_batch(mongoc_client_t *client, const bson_t *req, bson_t *out) {
    const char *api = text(req, "api");
    bool collection = !strcmp(api, "mongoc_collection_insert_many");
    if (!collection && strcmp(api, "mongoc_bulkwrite_execute")) exit(2);
    bson_error_t error = {0};
    bool automatic = !strcmp(text(req, "mode"), "automatic");
    bool enabled = automatic && configure(client, req, &error);
    BSON_APPEND_BOOL(out, "enabled", enabled);
    if (automatic && !enabled) {
        BSON_APPEND_BOOL(out, "invalidArgs", error.domain == MONGOC_ERROR_CLIENT &&
                         error.code == MONGOC_ERROR_CLIENT_INVALID_ENCRYPTION_ARG);
        BSON_APPEND_BOOL(out, "libraryRequired", strstr(error.message, "crypt_shared") != NULL);
        BSON_APPEND_BOOL(out, "success", false);
        BSON_APPEND_UTF8(out, "diagnostic", error.message);
        return;
    }
    const int32_t n = count_field(req, "count", 4);
    const int32_t size = count_field(req, "padding", 3 * 1024 * 1024);
    char *payload = bson_malloc((size_t)size + 1);
    memset(payload, 'x', (size_t)size);
    payload[size] = 0;
    bson_t *docs[4];
    for (int32_t i = 0; i < n; ++i) {
        docs[i] = bson_new();
        BSON_APPEND_INT32(docs[i], "_id", i);
        BSON_APPEND_UTF8(docs[i], "padding", payload);
    }
    bson_free(payload);
    bool success;
    int64_t inserted = 0;
    if (collection) {
        mongoc_collection_t *coll = mongoc_client_get_collection(client, "batches", "docs");
        bson_t reply;
        success = mongoc_collection_insert_many(coll, (const bson_t **)docs, (size_t)n, NULL, &reply, &error);
        bson_iter_t it;
        if (bson_iter_init_find(&it, &reply, "insertedCount")) inserted = bson_iter_as_int64(&it);
        bson_destroy(&reply);
        mongoc_collection_destroy(coll);
    } else {
        mongoc_bulkwrite_t *bulk = mongoc_client_bulkwrite_new(client);
        for (int32_t i = 0; i < n; ++i) {
            if (!mongoc_bulkwrite_append_insertone(bulk, "batches.docs", docs[i], NULL, &error)) exit(2);
        }
        mongoc_bulkwritereturn_t result = mongoc_bulkwrite_execute(bulk, NULL);
        success = result.exc == NULL && result.res != NULL;
        if (result.res) {
            inserted = mongoc_bulkwriteresult_insertedcount(result.res);
            mongoc_bulkwriteresult_destroy(result.res);
        }
        if (result.exc) {
            mongoc_bulkwriteexception_error(result.exc, &error);
            mongoc_bulkwriteexception_destroy(result.exc);
        }
        mongoc_bulkwrite_destroy(bulk);
    }
    for (int32_t i = 0; i < n; ++i) bson_destroy(docs[i]);
    BSON_APPEND_BOOL(out, "success", success);
    BSON_APPEND_INT32(out, "inserted", (int32_t)inserted);
    BSON_APPEND_BOOL(out, "selectionError", error.domain == MONGOC_ERROR_SERVER_SELECTION);
    if (!success) BSON_APPEND_UTF8(out, "diagnostic", error.message);
}
