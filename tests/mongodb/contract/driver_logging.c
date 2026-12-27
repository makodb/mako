/* Observe the pinned client's structured logger through public entry points.
 * Every borrowed value is serialized within its callback. */
#include "driver.h"
#include <stdlib.h>
#include <string.h>

static void parse_document(const bson_t *data, const char *key, bson_t *parsed) {
    bson_iter_t it;
    if (!bson_iter_init_find(&it, data, key) || !BSON_ITER_HOLDS_UTF8(&it)) return;
    uint32_t length;
    const char *value = bson_iter_utf8(&it, &length);
    bson_t *document = bson_new_from_json((const uint8_t *)value, length, NULL);
    if (document) {
        BSON_APPEND_DOCUMENT(parsed, key, document);
        bson_destroy(document);
    }
}

void BSON_CALL capture_entry(const mongoc_structured_log_entry_t *entry, void *data) {
    command_log_t *probe = data;
    if (!probe->messages) return;
    char key[16];
    const char *index;
    bson_uint32_to_string(probe->count++, &index, key, sizeof key);
    bson_t row, calls;
    if (!BSON_APPEND_DOCUMENT_BEGIN(probe->messages, index, &row) ||
        !BSON_APPEND_DOCUMENT_BEGIN(&row, "calls", &calls)) exit(2);
    const mongoc_structured_log_level_t level = mongoc_structured_log_entry_get_level(entry);
    const mongoc_structured_log_component_t component = mongoc_structured_log_entry_get_component(entry);
    BSON_APPEND_INT32(&calls, "mongoc_structured_log_entry_get_level", level);
    BSON_APPEND_INT32(&calls, "mongoc_structured_log_entry_get_component", component);
    BSON_APPEND_UTF8(&calls, "mongoc_structured_log_get_level_name", mongoc_structured_log_get_level_name(level));
    BSON_APPEND_UTF8(&calls, "mongoc_structured_log_get_component_name", mongoc_structured_log_get_component_name(component));
    BSON_APPEND_UTF8(&calls, "mongoc_structured_log_entry_get_message_string",
                     mongoc_structured_log_entry_get_message_string(entry));
    bson_t *message = mongoc_structured_log_entry_message_as_bson(entry);
    if (!message || !BSON_APPEND_DOCUMENT(&calls, "mongoc_structured_log_entry_message_as_bson", message) ||
        !bson_append_document_end(&row, &calls)) exit(2);
    /* Retain the original string. Parsing is an additional observation for
     * the unified format's matchAsDocument operator. */
    bson_t parsed = BSON_INITIALIZER;
    parse_document(message, "command", &parsed);
    parse_document(message, "reply", &parsed);
    BSON_APPEND_DOCUMENT(&row, "parsed", &parsed);
    bson_destroy(&parsed);
    bson_destroy(message);
    if (!bson_append_document_end(probe->messages, &row)) exit(2);
}

bool invoke_logging(mongoc_client_t *client, command_log_t *probe, const bson_t *req, bson_t *out) {
    const char *api = text(req, "api");
    const char prefix[] = "mongoc_structured_log_opts_";
    const bool install = !strcmp(api, "mongoc_client_set_structured_log_opts");
    if (!install && strncmp(api, prefix, sizeof prefix - 1)) return false;
    bool ok = true;
    const mongoc_structured_log_component_t command = MONGOC_STRUCTURED_LOG_COMPONENT_COMMAND;
    if (!strcmp(api, "mongoc_structured_log_opts_new")) {
        if (probe->options) exit(2);
        probe->options = mongoc_structured_log_opts_new();
        ok = probe->options != NULL;
    } else if (install) {
        const bool clear = bson_has_field(req, "clear");
        if (clear == (probe->options != NULL)) exit(2);
        ok = mongoc_client_set_structured_log_opts(client, probe->options);
        if (ok) probe->installed = !clear;
    } else if (!probe->options) {
        exit(2);
    } else if (!client && !strcmp(api, "mongoc_structured_log_opts_set_max_levels_from_env")) {
        ok = mongoc_structured_log_opts_set_max_levels_from_env(probe->options);
    } else if (!client && !strcmp(api, "mongoc_structured_log_opts_set_max_document_length_from_env")) {
        ok = mongoc_structured_log_opts_set_max_document_length_from_env(probe->options);
    } else if (!strcmp(api, "mongoc_structured_log_opts_set_handler")) {
        mongoc_structured_log_opts_set_handler(probe->options, capture_entry, probe);
    } else if (!strcmp(api, "mongoc_structured_log_opts_set_max_level_for_all_components")) {
        ok = mongoc_structured_log_opts_set_max_level_for_all_components(probe->options,
                                                                        MONGOC_STRUCTURED_LOG_LEVEL_EMERGENCY);
    } else if (!strcmp(api, "mongoc_structured_log_opts_set_max_level_for_component")) {
        ok = mongoc_structured_log_opts_set_max_level_for_component(probe->options, command,
                                                                   MONGOC_STRUCTURED_LOG_LEVEL_DEBUG);
    } else if (!strcmp(api, "mongoc_structured_log_opts_get_max_level_for_component")) {
        BSON_APPEND_INT32(out, "level", mongoc_structured_log_opts_get_max_level_for_component(probe->options, command));
    } else if (!strcmp(api, "mongoc_structured_log_opts_set_max_document_length")) {
        bson_iter_t it;
        if (!bson_iter_init_find(&it, req, "length") || !BSON_ITER_HOLDS_INT32(&it) || bson_iter_int32(&it) < 0) exit(2);
        ok = mongoc_structured_log_opts_set_max_document_length(probe->options, (size_t)bson_iter_int32(&it));
    } else if (!strcmp(api, "mongoc_structured_log_opts_get_max_document_length")) {
        BSON_APPEND_INT64(out, "length", (int64_t)mongoc_structured_log_opts_get_max_document_length(probe->options));
    } else if (!strcmp(api, "mongoc_structured_log_opts_destroy")) {
        mongoc_structured_log_opts_destroy(probe->options);
        probe->options = NULL;
    } else {
        exit(2);
    }
    BSON_APPEND_BOOL(out, "success", ok);
    return true;
}
