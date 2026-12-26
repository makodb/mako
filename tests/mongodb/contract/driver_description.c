/* Observe the public libmongoc selection and description APIs. Each handle
 * is owned independently. Accessors only borrow from a live handle. */
#include "driver.h"
#include <string.h>

typedef mongoc_server_description_t description_t;

static void release_array(description_state_t *state) {
    if (state->have_array) {
        mongoc_server_descriptions_destroy_all(state->array, state->count);
        state->array = NULL;
        state->count = 0;
        state->have_array = false;
    }
}

void destroy_descriptions(description_state_t *state) {
    release_array(state);
    mongoc_server_description_destroy(state->current);
    mongoc_server_description_destroy(state->copy);
    state->current = state->copy = NULL;
}

static description_t *source(const description_state_t *state, const bson_t *req) {
    const char *name = text(req, "from");
    if (!strcmp(name, "current")) {
        return state->current;
    }
    if (!strcmp(name, "copy")) {
        return state->copy;
    }
    if (!strcmp(name, "array") && state->array && state->count) {
        return state->array[0];
    }
    return NULL;
}

static bool observe(description_state_t *state, const char *api, const bson_t *req, bson_t *output) {
    description_t *sd = source(state, req);
    if (!sd) {
        return false;
    }
    if (!strcmp(api, "mongoc_server_description_new_copy")) {
        if (state->copy) {
            return false;
        }
        state->copy = mongoc_server_description_new_copy(sd);
        return state->copy != NULL;
    }
    if (!strcmp(api, "mongoc_server_description_destroy")) {
        if (sd == state->current) {
            state->current = NULL;
        } else if (sd == state->copy) {
            state->copy = NULL;
        } else {
            return false;
        }
        mongoc_server_description_destroy(sd);
        return true;
    }
    if (!strcmp(api, "mongoc_server_description_id")) {
        state->id = mongoc_server_description_id(sd);
        return BSON_APPEND_INT64(output, "value", (int64_t) state->id);
    }
    if (!strcmp(api, "mongoc_server_description_host")) {
        const mongoc_host_list_t *host = mongoc_server_description_host(sd);
        return host && BSON_APPEND_UTF8(output, "value", host->host_and_port);
    }
    if (!strcmp(api, "mongoc_server_description_type")) {
        return BSON_APPEND_UTF8(output, "value", mongoc_server_description_type(sd));
    }
    if (!strcmp(api, "mongoc_server_description_hello_response")) {
        return BSON_APPEND_DOCUMENT(output, "value", mongoc_server_description_hello_response(sd));
    }
    if (!strcmp(api, "mongoc_server_description_compressor_id")) {
        return BSON_APPEND_INT32(output, "value", mongoc_server_description_compressor_id(sd));
    }
    if (!strcmp(api, "mongoc_server_description_last_update_time")) {
        return BSON_APPEND_INT64(output, "value", mongoc_server_description_last_update_time(sd));
    }
    if (!strcmp(api, "mongoc_server_description_round_trip_time")) {
        return BSON_APPEND_INT64(output, "value", mongoc_server_description_round_trip_time(sd));
    }
    return false;
}

bool invoke_description(mongoc_client_t *client, description_state_t *state,
                        const bson_t *req, bson_t *output) {
    const char *api = text(req, "api");
    bool success = false;
    if (!strcmp(api, "mongoc_client_select_server")) {
        bson_iter_t it;
        if (!state->current && bson_iter_init_find(&it, req, "write") && BSON_ITER_HOLDS_BOOL(&it)) {
            bson_error_t error = {0};
            mongoc_read_prefs_t *prefs = NULL;
            if (bson_has_field(req, "preferences") && !strcmp(text(req, "preferences"), "secondary")) {
                prefs = mongoc_read_prefs_new(MONGOC_READ_SECONDARY);
            }
            state->current = mongoc_client_select_server(client, bson_iter_bool(&it), prefs, &error);
            mongoc_read_prefs_destroy(prefs);
            success = state->current != NULL;
            if (!success) {
                BSON_APPEND_BOOL(output, "selectionError",
                                 error.domain == MONGOC_ERROR_SERVER_SELECTION &&
                                 error.code == MONGOC_ERROR_SERVER_SELECTION_FAILURE);
            }
        }
    } else if (!strcmp(api, "mongoc_client_get_handshake_description")) {
        if (state->id && !state->current) {
            bson_error_t error = {0};
            state->current = mongoc_client_get_handshake_description(client, state->id, NULL, &error);
            success = state->current != NULL;
        }
    } else if (!strcmp(api, "mongoc_client_command_simple_with_server_id") &&
               (bson_has_field(req, "observeSelected") || bson_has_field(req, "primeRouter"))) {
        uint32_t id = state->id;
        bson_iter_t it;
        if (bson_iter_init_find(&it, req, "primeRouter")) {
            if (!BSON_ITER_HOLDS_INT32(&it) || !state->have_array || state->count != 2 ||
                bson_iter_int32(&it) < 0 || bson_iter_int32(&it) > 1) exit(2);
            description_t *sd = state->array[bson_iter_int32(&it)];
            if (strcmp(mongoc_server_description_type(sd), "Mongos")) exit(2);
            id = mongoc_server_description_id(sd);
        }
        if (id && !state->current) {
            bson_error_t error = {0};
            bson_t cmd, reply;
            subdoc(req, "command", &cmd);
            success = mongoc_client_command_simple_with_server_id(
                client, text(req, "database"), &cmd, NULL, id, &reply, &error);
            BSON_APPEND_DOCUMENT(output, "reply", &reply);
            if (!success) BSON_APPEND_UTF8(output, "error", error.message);
            bson_destroy(&cmd);
            bson_destroy(&reply);
        }
    } else if (!strcmp(api, "mongoc_client_get_server_description")) {
        if (state->id && !state->current) {
            state->current = mongoc_client_get_server_description(client, state->id);
            success = state->current != NULL;
        }
    } else if (!strcmp(api, "mongoc_client_get_server_descriptions")) {
        if (!state->have_array) {
            state->array = mongoc_client_get_server_descriptions(client, &state->count);
            state->have_array = true;
            success = state->array != NULL || !state->count;
            BSON_APPEND_INT32(output, "count", (int32_t) state->count);
            const bool sample_members = bson_has_field(req, "sampleMembers");
            if (sample_members || bson_has_field(req, "sampleRouters")) {
                bson_t routers = BSON_INITIALIZER;
                for (size_t i = 0; i < state->count; ++i) {
                    description_t *sd = state->array[i];
                    const mongoc_host_list_t *host = mongoc_server_description_host(sd);
                    bson_t row = BSON_INITIALIZER;
                    BSON_APPEND_UTF8(&row, "host", host->host_and_port);
                    BSON_APPEND_UTF8(&row, "type", mongoc_server_description_type(sd));
                    if (sample_members) {
                        BSON_APPEND_INT64(&row, "roundTrip", mongoc_server_description_round_trip_time(sd));
                    }
                    append_doc(&routers, (uint32_t)i, &row);
                    bson_destroy(&row);
                }
                BSON_APPEND_ARRAY(output, sample_members ? "members" : "routers", &routers);
                bson_destroy(&routers);
            }
        }
    } else if (!strcmp(api, "mongoc_server_descriptions_destroy_all")) {
        success = state->have_array;
        release_array(state);
    } else if (!strncmp(api, "mongoc_server_description_", strlen("mongoc_server_description_"))) {
        success = observe(state, api, req, output);
    } else {
        return false;
    }
    BSON_APPEND_BOOL(output, "success", success);
    return true;
}
