/* Type conversions for the collection and database catalog helpers. */
#include "driver.h"
#include <stdlib.h>
#include <string.h>

bool invoke_database_helper(mongoc_client_t *client, const bson_t *req, bson_t *output) {
    const char *api = text(req, "api");
    bool drop = !strcmp(api, "mongoc_database_drop");
    bool add = !strcmp(api, "mongoc_database_add_user");
    bool remove = !strcmp(api, "mongoc_database_remove_user");
    if (!drop && !add && !remove && strcmp(api, "mongoc_database_remove_all_users")) {
        return false;
    }
    const char *name = text(req, "database");
    if (drop ? (strcmp(name, "catalog_native_disposable") && strcmp(name, "catalog_native_enumerated"))
             : (strcmp(name, "roles_users_native") || !mongoc_uri_get_tls(mongoc_client_get_uri(client)))) {
        exit(2);
    }
    bson_t cmd;
    subdoc(req, "command", &cmd);
    mongoc_database_t *db = mongoc_client_get_database(client, name);
    bson_error_t error = {0};
    bool ok;
    if (drop) {
        ok = mongoc_database_drop(db, &error);
    } else if (add) {
        bson_t roles, custom;
        subdoc(&cmd, "roles", &roles);
        subdoc(&cmd, "customData", &custom);
        ok = mongoc_database_add_user(db, text(&cmd, "createUser"), text(&cmd, "pwd"),
                                      bson_has_field(&cmd, "roles") ? &roles : NULL,
                                      bson_has_field(&cmd, "customData") ? &custom : NULL, &error);
        bson_destroy(&custom);
        bson_destroy(&roles);
    } else if (remove) {
        ok = mongoc_database_remove_user(db, text(&cmd, "dropUser"), &error);
    } else {
        ok = mongoc_database_remove_all_users(db, &error);
    }
    mongoc_database_destroy(db);
    bson_destroy(&cmd);
    BSON_APPEND_BOOL(output, "success", ok);
    if (!ok) {
        bson_t issue = BSON_INITIALIZER;
        BSON_APPEND_UTF8(&issue, "domain", error.domain == MONGOC_ERROR_SERVER ? "server" : "other");
        BSON_APPEND_INT32(&issue, "code", (int32_t)error.code);
        BSON_APPEND_UTF8(&issue, "message", error.message);
        BSON_APPEND_DOCUMENT(output, "error", &issue);
        bson_destroy(&issue);
    }
    return true;
}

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

static bool submit_models(mongoc_collection_t *coll, settings_slot_t slots[2], const bson_t *req,
                          const bson_t *opts, bson_t *output, bson_error_t *error) {
    bson_t ids, reply;
    subdoc(req, "modelSlots", &ids);
    mongoc_index_model_t *models[2];
    size_t count = 0;
    bson_iter_t it;
    if (!bson_iter_init(&it, &ids)) exit(2);
    while (bson_iter_next(&it)) {
        if (!BSON_ITER_HOLDS_INT32(&it) || count == 2) exit(2);
        int32_t slot = bson_iter_int32(&it);
        if (slot < 0 || slot > 1 || !slots[slot].index_model) exit(2);
        if (count && models[0] == slots[slot].index_model) exit(2);
        models[count++] = slots[slot].index_model;
    }
    if (!count) exit(2);
    bool ok = mongoc_collection_create_indexes_with_opts(coll, models, count, opts, &reply, error);
    BSON_APPEND_DOCUMENT(output, "reply", &reply);
    bson_destroy(&reply);
    bson_destroy(&ids);
    return ok;
}

bool invoke_catalog(mongoc_client_t *client, mongoc_collection_t *coll, const bson_t *req,
                    const bson_t *opts, bson_t *output, bson_error_t *error, bool *ok,
                    settings_slot_t slots[2]) {
    const char *api = text(req, "api");
    if (!strcmp(api, "mongoc_index_model_new")) {
        settings_slot_t *slot = requested_slot(slots, req, "modelSlot");
        if (slot->index_model) exit(2);
        bson_t keys, options;
        subdoc(req, "keys", &keys);
        subdoc(req, "options", &options);
        // Destroy owned inputs before a later call uses the retained model.
        bson_t *k = bson_copy(&keys);
        bson_t *o = bson_has_field(req, "options") ? bson_copy(&options) : NULL;
        slot->index_model = mongoc_index_model_new(k, o);
        bson_destroy(o);
        bson_destroy(k);
        bson_destroy(&options);
        bson_destroy(&keys);
        *ok = slot->index_model != NULL;
    } else if (!strcmp(api, "mongoc_index_model_destroy")) {
        settings_slot_t *slot = requested_slot(slots, req, "modelSlot");
        if (!slot->index_model) exit(2);
        mongoc_index_model_destroy(slot->index_model);
        slot->index_model = NULL;
        *ok = true;
    } else if (!strcmp(api, "mongoc_collection_rename_with_opts") || !strcmp(api, "mongoc_collection_rename")) {
        const char *database = bson_has_field(req, "newDatabase") ? text(req, "newDatabase") : NULL;
        bson_iter_t it;
        if (!bson_iter_init_find(&it, req, "dropTarget") || !BSON_ITER_HOLDS_BOOL(&it)) {
            exit(2);
        }
        *ok = !strcmp(api, "mongoc_collection_rename")
            ? mongoc_collection_rename(coll, database, text(req, "newName"), bson_iter_bool(&it), error)
            : mongoc_collection_rename_with_opts(coll, database, text(req, "newName"), bson_iter_bool(&it),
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
    } else if (!strcmp(api, "mongoc_client_find_databases")) {
#pragma GCC diagnostic push
#pragma GCC diagnostic ignored "-Wdeprecated-declarations"
        *ok = drain(mongoc_client_find_databases(client, error), output, error);
    } else if (!strcmp(api, "mongoc_client_get_database_names")) {
        *ok = name_result(mongoc_client_get_database_names(client, error), output);
#pragma GCC diagnostic pop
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
        *ok = bson_has_field(req, "modelSlots") ? submit_models(coll, slots, req, opts, output, error)
                                               : create_indexes(coll, req, opts, output, error);
    } else if (!strcmp(api, "mongoc_collection_drop")) {
        *ok = mongoc_collection_drop(coll, error);
    } else if (!strcmp(api, "mongoc_collection_drop_index")) {
        *ok = mongoc_collection_drop_index(coll, text(req, "index"), error);
    } else if (!strcmp(api, "mongoc_collection_drop_index_with_opts")) {
        *ok = mongoc_collection_drop_index_with_opts(coll, text(req, "index"), opts, error);
    } else if (!strcmp(api, "mongoc_collection_drop_with_opts")) {
        *ok = mongoc_collection_drop_with_opts(coll, opts, error);
    } else if (!strcmp(api, "mongoc_database_drop_with_opts")) {
        const char *name = text(req, "database");
        bool causal = !strcmp(name, "contract_causal_disposable") && bson_has_field(req, "useSession");
        bool concern = !strcmp(name, "contract_ack_disposable") &&
                       (bson_has_field(req, "injectConcern") || bson_has_field(req, "observeServerReplies"));
        bool session = bson_has_field(req, "sessionDatabase") &&
                       (!strcmp(name, "catalog_session_first") || !strcmp(name, "catalog_session_second"));
        if (!causal && !concern && !session) {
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
            owner_preference(NULL, db, req);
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
