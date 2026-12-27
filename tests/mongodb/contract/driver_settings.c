/* Caller-owned C settings. Serialize accessor results while their owner lives. */
#include "driver.h"
#include <stdlib.h>
#include <string.h>

static bool boolean(const bson_t *req, const char *field) {
    bson_iter_t it;
    if (!bson_iter_init_find(&it, req, field) || !BSON_ITER_HOLDS_BOOL(&it)) {
        exit(2);
    }
    return bson_iter_bool(&it);
}

static void observe_flag(const mongoc_optional_t *flag, bson_t *out) {
    BSON_APPEND_BOOL(out, "present", mongoc_optional_is_set(flag));
    BSON_APPEND_BOOL(out, "value", mongoc_optional_value(flag));
}

static bool optional(const char *api, settings_slot_t *slot, settings_slot_t *copy,
                     const bson_t *req, bson_t *out) {
    if (!strcmp(api, "mongoc_optional_init")) {
        mongoc_optional_init(&slot->flag);
        slot->initialized = true;
    } else if (!slot->initialized) {
        exit(2);
    } else if (!strcmp(api, "mongoc_optional_is_set")) {
        BSON_APPEND_BOOL(out, "value", mongoc_optional_is_set(&slot->flag));
    } else if (!strcmp(api, "mongoc_optional_value")) {
        BSON_APPEND_BOOL(out, "value", mongoc_optional_value(&slot->flag));
    } else if (!strcmp(api, "mongoc_optional_set_value")) {
        mongoc_optional_set_value(&slot->flag, boolean(req, "value"));
    } else if (!strcmp(api, "mongoc_optional_copy") && slot != copy && copy->initialized) {
        mongoc_optional_copy(&slot->flag, &copy->flag);
    } else {
        exit(2);
    }
    return true;
}

static bool server_options(const char *api, settings_slot_t *slot, settings_slot_t *copy,
                           mongoc_client_t *client, const bson_t *req, bson_t *out) {
    const mongoc_server_api_version_t sentinel = (mongoc_server_api_version_t) 99;
    mongoc_server_api_t *handle = slot->server_api;
    if (!strcmp(api, "mongoc_server_api_version_from_string")) {
        mongoc_server_api_version_t version = sentinel;
        bool ok = mongoc_server_api_version_from_string(text(req, "text"), &version);
        BSON_APPEND_BOOL(out, "isV1", version == MONGOC_SERVER_API_V1);
        BSON_APPEND_BOOL(out, "unchanged", version == sentinel);
        return ok;
    } else if (!strcmp(api, "mongoc_server_api_version_to_string")) {
        const char *name = mongoc_server_api_version_to_string(
            boolean(req, "known") ? MONGOC_SERVER_API_V1 : sentinel);
        if (name) {
            BSON_APPEND_UTF8(out, "value", name);
        } else {
            BSON_APPEND_NULL(out, "value");
        }
    } else if (!strcmp(api, "mongoc_server_api_new") && !handle) {
        slot->server_api = mongoc_server_api_new(MONGOC_SERVER_API_V1);
        return slot->server_api != NULL;
    } else if (!handle) {
        exit(2);
    } else if (!strcmp(api, "mongoc_server_api_copy") && !copy->server_api) {
        copy->server_api = mongoc_server_api_copy(handle);
        return copy->server_api != NULL;
    } else if (!strcmp(api, "mongoc_server_api_destroy")) {
        mongoc_server_api_destroy(handle);
        slot->server_api = NULL;
    } else if (!strcmp(api, "mongoc_server_api_strict")) {
        mongoc_server_api_strict(handle, boolean(req, "value"));
    } else if (!strcmp(api, "mongoc_server_api_deprecation_errors")) {
        mongoc_server_api_deprecation_errors(handle, boolean(req, "value"));
    } else if (!strcmp(api, "mongoc_server_api_get_version")) {
        BSON_APPEND_BOOL(out, "isV1", mongoc_server_api_get_version(handle) == MONGOC_SERVER_API_V1);
    } else if (!strcmp(api, "mongoc_server_api_get_strict")) {
        observe_flag(mongoc_server_api_get_strict(handle), out);
    } else if (!strcmp(api, "mongoc_server_api_get_deprecation_errors")) {
        observe_flag(mongoc_server_api_get_deprecation_errors(handle), out);
    } else if (!strcmp(api, "mongoc_client_set_server_api")) {
        bson_error_t error = {0};
        if (!mongoc_client_set_server_api(client, handle, &error)) {
            BSON_APPEND_UTF8(out, "error", error.message);
            return false;
        }
    } else {
        exit(2);
    }
    return true;
}

bool invoke_settings(mongoc_client_t *client, settings_slot_t slots[2], const bson_t *req, bson_t *out) {
    bson_iter_t it;
    if (!bson_iter_init_find(&it, req, "settingsSlot")) {
        return false;
    }
    if (!BSON_ITER_HOLDS_INT32(&it) || bson_iter_int32(&it) < 0 || bson_iter_int32(&it) > 1) {
        exit(2);
    }
    const char *api = text(req, "api");
    settings_slot_t *slot = &slots[bson_iter_int32(&it)];
    bool ok;
    if (!strncmp(api, "mongoc_transaction_opts_", strlen("mongoc_transaction_opts_")) ||
        !strncmp(api, "mongoc_session_opts_", strlen("mongoc_session_opts_"))) {
        ok = observe_session_options(api, slots, slot, req, out);
    } else if (!strncmp(api, "mongoc_find_and_modify_opts_", strlen("mongoc_find_and_modify_opts_"))) {
        ok = observe_modify(api + strlen("mongoc_find_and_modify_opts_"), slot, req, out);
    } else if (!strncmp(api, "mongoc_optional_", strlen("mongoc_optional_"))) {
        ok = optional(api, slot, &slots[1], req, out);
    } else if (!strncmp(api, "mongoc_server_api_", strlen("mongoc_server_api_")) ||
               !strcmp(api, "mongoc_client_set_server_api")) {
        ok = server_options(api, slot, &slots[1], client, req, out);
    } else {
        ok = observe_policy(api, slot, &slots[1], req, out);
    }
    BSON_APPEND_BOOL(out, "success", ok);
    return true;
}

bool owns_namespaces(const settings_slot_t slots[2]) {
    return slots[0].database || slots[1].database || slots[0].collection || slots[1].collection;
}

void destroy_settings(settings_slot_t slots[2]) {
    for (int i = 0; i < 2; i++) {
        mongoc_collection_destroy(slots[i].collection);
        mongoc_database_destroy(slots[i].database);
        mongoc_server_api_destroy(slots[i].server_api);
        mongoc_find_and_modify_opts_destroy(slots[i].modify);
        mongoc_index_model_destroy(slots[i].index_model);
        mongoc_session_opts_destroy(slots[i].session_opts);
        mongoc_transaction_opts_destroy(slots[i].txn);
        mongoc_read_prefs_destroy(slots[i].prefs);
        mongoc_read_concern_destroy(slots[i].read);
        mongoc_write_concern_destroy(slots[i].write);
    }
}
