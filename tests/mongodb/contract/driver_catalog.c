/* Type conversions for the collection and database catalog helpers. */
#include "driver.h"
#include <stdlib.h>
#include <string.h>

static bool name_result(char **names, bson_t *output) {
    if (!names) {
        return false;
    }
    bson_array_builder_t *array;
    BSON_APPEND_ARRAY_BUILDER_BEGIN(output, "names", &array);
    for (size_t i = 0; names[i]; i++) {
        bson_array_builder_append_utf8(array, names[i], -1);
    }
    bson_append_array_builder_end(output, array);
    bson_strfreev(names);
    return true;
}

static bool create_indexes(mongoc_collection_t *coll, const bson_t *req, const bson_t *opts,
                           bson_t *output, bson_error_t *error) {
    bson_t items, reply;
    subdoc(req, "models", &items);
    uint32_t n = bson_count_keys(&items);
    mongoc_index_model_t **models = bson_malloc0(n * sizeof(*models));
    for (uint32_t i = 0; i < n; i++) {
        const char *key;
        char buffer[16];
        bson_uint32_to_string(i, &key, buffer, sizeof buffer);
        bson_t item, keys, options;
        subdoc(&items, key, &item);
        subdoc(&item, "keys", &keys);
        subdoc(&item, "options", &options);
        models[i] = mongoc_index_model_new(&keys, &options);
        bson_destroy(&options);
        bson_destroy(&keys);
        bson_destroy(&item);
    }
    bool ok = mongoc_collection_create_indexes_with_opts(coll, models, n, opts, &reply, error);
    BSON_APPEND_DOCUMENT(output, "reply", &reply);
    bson_destroy(&reply);
    for (uint32_t i = 0; i < n; i++) {
        mongoc_index_model_destroy(models[i]);
    }
    bson_free(models);
    bson_destroy(&items);
    return ok;
}

bool invoke_catalog(mongoc_client_t *client, mongoc_collection_t *coll, const bson_t *req,
                    const bson_t *opts, bson_t *output, bson_error_t *error, bool *ok) {
    const char *api = text(req, "api");
    if (!strcmp(api, "mongoc_collection_rename_with_opts")) {
        const char *database = bson_has_field(req, "newDatabase") ? text(req, "newDatabase") : NULL;
        bson_iter_t it;
        if (!bson_iter_init_find(&it, req, "dropTarget") || !BSON_ITER_HOLDS_BOOL(&it)) {
            exit(2);
        }
        *ok = mongoc_collection_rename_with_opts(coll, database, text(req, "newName"), bson_iter_bool(&it),
                                                 opts, error);
        BSON_APPEND_UTF8(output, "name", mongoc_collection_get_name(coll));
        if (*ok) {
            // Exercise the updated handle before the adapter releases it.
            bson_t filter = BSON_INITIALIZER;
            *ok = drain(mongoc_collection_find_with_opts(coll, &filter, NULL, NULL), output, error);
            bson_destroy(&filter);
        }
    } else if (!strcmp(api, "mongoc_collection_find_indexes_with_opts")) {
        *ok = drain(mongoc_collection_find_indexes_with_opts(coll, opts), output, error);
    } else if (!strcmp(api, "mongoc_client_find_databases_with_opts")) {
        *ok = drain(mongoc_client_find_databases_with_opts(client, opts), output, error);
    } else if (!strcmp(api, "mongoc_client_get_database_names_with_opts")) {
        *ok = name_result(mongoc_client_get_database_names_with_opts(client, opts, error), output);
    } else if (!strcmp(api, "mongoc_collection_keys_to_index_string")) {
        bson_t keys;
        subdoc(req, "keys", &keys);
        char *name = mongoc_collection_keys_to_index_string(&keys);
        *ok = name != NULL;
        if (name) {
            BSON_APPEND_UTF8(output, "name", name);
            bson_free(name);
        }
        bson_destroy(&keys);
    } else if (!strcmp(api, "mongoc_collection_create_indexes_with_opts")) {
        *ok = create_indexes(coll, req, opts, output, error);
    } else if (!strcmp(api, "mongoc_collection_drop_index_with_opts")) {
        *ok = mongoc_collection_drop_index_with_opts(coll, text(req, "index"), opts, error);
    } else if (!strcmp(api, "mongoc_collection_drop_with_opts")) {
        *ok = mongoc_collection_drop_with_opts(coll, opts, error);
    } else if (!strcmp(api, "mongoc_database_drop_with_opts")) {
        const char *name = text(req, "database");
        bool causal = !strcmp(name, "contract_causal_disposable") && bson_has_field(req, "useSession");
        bool concern = !strcmp(name, "contract_ack_disposable") &&
                       (bson_has_field(req, "injectConcern") || bson_has_field(req, "observeServerReplies"));
        if (!causal && !concern) {
            exit(2);
        }
        mongoc_database_t *db = mongoc_client_get_database(client, name);
        *ok = mongoc_database_drop_with_opts(db, opts, error);
        mongoc_database_destroy(db);
    } else if (!strcmp(api, "mongoc_database_find_collections_with_opts") ||
               !strcmp(api, "mongoc_database_command_with_opts") ||
               !strcmp(api, "mongoc_database_get_collection_names_with_opts") ||
               !strcmp(api, "mongoc_database_aggregate") ||
               !strcmp(api, "mongoc_database_create_collection") ||
               !strcmp(api, "mongoc_database_has_collection")) {
        const char *name = bson_has_field(req, "database") ? text(req, "database") : "contract";
        mongoc_database_t *db = mongoc_client_get_database(client, name);
        if (!strcmp(api, "mongoc_database_command_with_opts")) {
            bson_t command, reply;
            subdoc(req, "command", &command);
            *ok = mongoc_database_command_with_opts(db, &command, NULL, opts, &reply, error);
            BSON_APPEND_DOCUMENT(output, "reply", &reply);
            bson_destroy(&reply);
            bson_destroy(&command);
        } else if (!strcmp(api, "mongoc_database_aggregate")) {
            aggregate_preference(NULL, db, req);
            bson_t pipeline;
            subdoc(req, "pipeline", &pipeline);
            *ok = drain(mongoc_database_aggregate(db, &pipeline, opts, NULL), output, error);
            bson_destroy(&pipeline);
        } else if (!strcmp(api, "mongoc_database_find_collections_with_opts")) {
            *ok = drain(mongoc_database_find_collections_with_opts(db, opts), output, error);
        } else if (!strcmp(api, "mongoc_database_get_collection_names_with_opts")) {
            *ok = name_result(mongoc_database_get_collection_names_with_opts(db, opts, error), output);
        } else if (!strcmp(api, "mongoc_database_create_collection")) {
            mongoc_collection_t *created =
                mongoc_database_create_collection(db, text(req, "collection"), opts, error);
            *ok = created != NULL;
            if (created) {
                BSON_APPEND_UTF8(output, "name", mongoc_collection_get_name(created));
                mongoc_collection_destroy(created);
            }
        } else {
            /* Exercise the documented clearing of a caller-provided error. */
            error->domain = 1;
            error->code = 1;
            strcpy(error->message, "previous");
            bool present = mongoc_database_has_collection(db, text(req, "collection"), error);
            BSON_APPEND_BOOL(output, "exists", present);
            BSON_APPEND_INT32(output, "errorDomain", (int32_t)error->domain);
            BSON_APPEND_INT32(output, "errorCode", (int32_t)error->code);
            BSON_APPEND_UTF8(output, "errorMessage", error->message);
            *ok = error->code == 0;
        }
        mongoc_database_destroy(db);
    } else {
        return false;
    }
    return true;
}
