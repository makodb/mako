/* Copy all event-scoped values before returning to libmongoc. */
#include "driver.h"

#include <stdlib.h>
#include <string.h>

static _Thread_local command_probe_t *registered;

static void append_row(bson_t *array, uint32_t n, const bson_t *row) {
    char key[16];
    const char *text_key;
    bson_uint32_to_string(n, &text_key, key, sizeof key);
    BSON_APPEND_DOCUMENT(array, text_key, row);
}

static void emit(command_probe_t *probe, const char *phase, bson_t *calls) {
    bson_t item = BSON_INITIALIZER;
    BSON_APPEND_UTF8(&item, "phase", phase);
    BSON_APPEND_DOCUMENT(&item, "calls", calls);
    append_row(probe->events, probe->count++, &item);
    bson_destroy(&item);
    bson_destroy(calls);
}

static bool same_host(const mongoc_host_list_t *host, const mongoc_host_list_t *seed) {
    return host && seed && host->port == seed->port && !strcmp(host->host, seed->host);
}

/* Use the public symbol as the key, including for the three different
 * typed event objects. Never export an address or a context pointer. */
#define GET(phase, key) mongoc_apm_command_##phase##_get_##key(event)
#define NAME(phase, key) "mongoc_apm_command_" #phase "_get_" #key
#define COMMON(phase)                                                                                      \
    command_probe_t *probe = registered;                                                                   \
    if (!probe || !probe->events) return;                                                                  \
    bson_t calls = BSON_INITIALIZER;                                                                        \
    BSON_APPEND_BOOL(&calls, NAME(phase, context), GET(phase, context) == probe);                           \
    const char *command_name = GET(phase, command_name);                                                    \
    const char *database = GET(phase, database_name);                                                       \
    BSON_APPEND_UTF8(&calls, NAME(phase, command_name), command_name);                                     \
    BSON_APPEND_UTF8(&calls, NAME(phase, database_name), database);                                         \
    BSON_APPEND_BOOL(&calls, NAME(phase, host), same_host(GET(phase, host), probe->host));                 \
    const bson_oid_t *service_id = GET(phase, service_id);                                                  \
    if (service_id) {                                                                                      \
        BSON_APPEND_OID(&calls, NAME(phase, service_id), service_id);                                       \
    } else {                                                                                               \
        BSON_APPEND_NULL(&calls, NAME(phase, service_id));                                                  \
    }                                                                                                      \
    BSON_APPEND_INT64(&calls, NAME(phase, request_id), GET(phase, request_id));                            \
    BSON_APPEND_INT64(&calls, NAME(phase, operation_id), GET(phase, operation_id));                        \
    BSON_APPEND_INT64(&calls, NAME(phase, server_id), GET(phase, server_id));                              \
    BSON_APPEND_INT64(&calls, NAME(phase, server_connection_id_int64), GET(phase, server_connection_id_int64))

static void server_changed(const mongoc_apm_server_changed_t *event) {
    command_probe_t *probe = registered;
    if (!probe || !probe->discovery) return;
    bson_t row = BSON_INITIALIZER;
    const mongoc_server_description_t *before = mongoc_apm_server_changed_get_previous_description(event);
    const mongoc_server_description_t *after = mongoc_apm_server_changed_get_new_description(event);
    BSON_APPEND_BOOL(&row, "mongoc_apm_server_changed_get_context", mongoc_apm_server_changed_get_context(event) == probe);
    BSON_APPEND_BOOL(&row, "mongoc_apm_server_changed_get_host",
                     same_host(mongoc_apm_server_changed_get_host(event), probe->host));
    BSON_APPEND_UTF8(&row, "mongoc_apm_server_changed_get_previous_description",
                     before ? mongoc_server_description_type(before) : "");
    BSON_APPEND_UTF8(&row, "mongoc_apm_server_changed_get_new_description",
                     after ? mongoc_server_description_type(after) : "");
    append_row(probe->discovery, probe->discovery_count++, &row);
    bson_destroy(&row);
}

static void heartbeat_succeeded(const mongoc_apm_server_heartbeat_succeeded_t *event) {
    command_probe_t *probe = registered;
    if (!probe || !probe->discovery) return;
    bson_t row = BSON_INITIALIZER;
    BSON_APPEND_BOOL(&row, "mongoc_apm_server_heartbeat_succeeded_get_context",
                     mongoc_apm_server_heartbeat_succeeded_get_context(event) == probe);
    BSON_APPEND_BOOL(&row, "mongoc_apm_server_heartbeat_succeeded_get_host",
                     same_host(mongoc_apm_server_heartbeat_succeeded_get_host(event), probe->host));
    BSON_APPEND_BOOL(&row, "mongoc_apm_server_heartbeat_succeeded_get_awaited",
                     mongoc_apm_server_heartbeat_succeeded_get_awaited(event));
    BSON_APPEND_INT64(&row, "mongoc_apm_server_heartbeat_succeeded_get_duration",
                      mongoc_apm_server_heartbeat_succeeded_get_duration(event));
    BSON_APPEND_DOCUMENT(&row, "mongoc_apm_server_heartbeat_succeeded_get_reply",
                         mongoc_apm_server_heartbeat_succeeded_get_reply(event));
    append_row(probe->discovery, probe->discovery_count++, &row);
    bson_destroy(&row);
}

static void command_started(const mongoc_apm_command_started_t *event) {
    COMMON(started);
    const bson_t *body = GET(started, command);
    BSON_APPEND_DOCUMENT(&calls, NAME(started, command), body);
    bson_t row = BSON_INITIALIZER;
    BSON_APPEND_UTF8(&row, "name", command_name);
    BSON_APPEND_UTF8(&row, "database", database);
    BSON_APPEND_DOCUMENT(&row, "command", body);
    append_row(probe->started, probe->starts++, &row);
    bson_destroy(&row);
    emit(probe, "started", &calls);
}

static void command_succeeded(const mongoc_apm_command_succeeded_t *event) {
    COMMON(succeeded);
    BSON_APPEND_INT64(&calls, NAME(succeeded, duration), GET(succeeded, duration));
    BSON_APPEND_DOCUMENT(&calls, NAME(succeeded, reply), GET(succeeded, reply));
    emit(probe, "succeeded", &calls);
}

static void command_failed(const mongoc_apm_command_failed_t *event) {
    COMMON(failed);
    BSON_APPEND_INT64(&calls, NAME(failed, duration), GET(failed, duration));
    const bson_t *reply = GET(failed, reply);
    if (reply) BSON_APPEND_DOCUMENT(&calls, NAME(failed, reply), reply);
    bson_error_t error = {0};
    mongoc_apm_command_failed_get_error(event, &error);
    bson_t issue = BSON_INITIALIZER;
    BSON_APPEND_UTF8(&issue, "domain", error.domain == MONGOC_ERROR_SERVER ? "server" : "other");
    BSON_APPEND_INT32(&issue, "code", (int32_t)error.code);
    BSON_APPEND_UTF8(&issue, "message", error.message);
    BSON_APPEND_DOCUMENT(&calls, NAME(failed, error), &issue);
    bson_destroy(&issue);
    emit(probe, "failed", &calls);
}

bool invoke_apm(mongoc_client_t *client, command_probe_t *probe, const bson_t *req, bson_t *output) {
    const char *api = text(req, "api");
    bool ok = true;
    if (!strcmp(api, "mongoc_apm_callbacks_new")) {
        if (probe->table) exit(2);
        probe->table = mongoc_apm_callbacks_new();
        ok = probe->table != NULL;
    } else if (!strcmp(api, "mongoc_client_set_apm_callbacks")) {
        bool clear = bson_has_field(req, "clear");
        if (clear == (probe->table != NULL)) exit(2);
        registered = probe;
        ok = mongoc_client_set_apm_callbacks(client, probe->table, clear ? NULL : probe);
    } else if (!probe->table) {
        return false;
    } else if (!strcmp(api, "mongoc_apm_set_command_started_cb")) {
        mongoc_apm_set_command_started_cb(probe->table, command_started);
    } else if (!strcmp(api, "mongoc_apm_set_command_succeeded_cb")) {
        mongoc_apm_set_command_succeeded_cb(probe->table, command_succeeded);
    } else if (!strcmp(api, "mongoc_apm_set_command_failed_cb")) {
        mongoc_apm_set_command_failed_cb(probe->table, command_failed);
    } else if (!strcmp(api, "mongoc_apm_set_server_changed_cb")) {
        mongoc_apm_set_server_changed_cb(probe->table, server_changed);
    } else if (!strcmp(api, "mongoc_apm_set_server_heartbeat_succeeded_cb")) {
        mongoc_apm_set_server_heartbeat_succeeded_cb(probe->table, heartbeat_succeeded);
    } else if (!strcmp(api, "mongoc_apm_callbacks_destroy")) {
        mongoc_apm_callbacks_destroy(probe->table);
        probe->table = NULL;
    } else {
        return false;
    }
    BSON_APPEND_BOOL(output, "success", ok);
    return true;
}
