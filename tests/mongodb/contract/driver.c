/* A thin libmongoc adapter. No assertions about the target live in this file.
 * One local BSON request in, one BSON observation out. All ordinary protocol
 * work (including cursor iteration and command monitoring) uses libmongoc. */
#include "driver.h"
#ifdef MONGODB_ENCRYPTION_ADAPTER
void kmip_stream(mongoc_client_t *client, const bson_t *req, bson_t *out);
void kms_tls_constructor(mongoc_client_t *client, const bson_t *req, bson_t *out);
int observed_child(int argc, char **argv);
void automatic_batch(mongoc_client_t *client, const bson_t *req, bson_t *out);
bool vault_closed(void);
void invoke_vault(mongoc_client_t *client, mongoc_client_t *vault, void *monitor, const bson_t *req, bson_t *out);
void vault_observe(const bson_t *req, bson_t *out);
#endif
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <errno.h>
#include <sys/wait.h>
#include <unistd.h>

typedef struct {
    bson_t *events;
    uint32_t count;
    bson_t *metadata;
    uint32_t metadata_count;
    bson_t *checkout_failures;
    uint32_t checkout_count;
    bool cursor;
    bool write_result;
    bool server_replies;
    bool decryption_events;
    bool snapshot;
    bool attempts;
    bool attempt_errors;
    bool attempt_ports;
    bool attempt_members;
    mongoc_client_t *retry_control;
    const bson_t *after_attempt;
    bool router;
    bool selected;
    bool watch_target;
    bool cursor_service;
    bool operation;
} monitor_t;

/* The library's default handler may write retry diagnostics to stdout,
 * which is reserved exclusively for framed BSON observations. */
static _Thread_local bool warned;
static _Thread_local bool unsupported_compressor;
static _Thread_local int32_t unsupported_uri_options;
static _Thread_local bool revoked_certificate;
static _Thread_local bool required_staple;
static _Thread_local bool logged_error;

static void driver_log(mongoc_log_level_t level, const char *domain, const char *message, void *data) {
    (void) data;
    if (level == MONGOC_LOG_LEVEL_WARNING) {
        warned = true;
        if (strstr(message, "Unsupported compressor in URI option")) unsupported_compressor = true;
        if (strstr(message, "Unsupported URI option at query position ")) ++unsupported_uri_options;
    }
    if (level == MONGOC_LOG_LEVEL_ERROR) {
        logged_error = true;
        if (strstr(message, "OCSP Certificate Status: Revoked")) revoked_certificate = true;
        if (strstr(message, "Server must contain a stapled response")) required_staple = true;
    }
    fprintf(stderr, "%s %s: %s\n", mongoc_log_level_str(level), domain, message);
}

void append_doc(bson_t *array, uint32_t index, const bson_t *doc) {
    char buffer[16];
    const char *key;
    bson_uint32_to_string(index, &key, buffer, sizeof buffer);
    BSON_APPEND_DOCUMENT(array, key, doc);
}

static void cursor_metadata(const bson_t *reply, bson_t *fields);

/* Public retry prose requires a different one-shot or persistent failure
 * between attempts. Never reenter the application client from a callback. */
static void retry_control(monitor_t *monitor, const char *phase, const char *name, const bson_t *reply,
                          bson_t *row) {
    if (!monitor->after_attempt || !reply || monitor->metadata_count != 1) return;
    bson_t change, command;
    subdoc(monitor->after_attempt, "afterAttempt", &change);
    if (strcmp(phase, text(&change, "phase")) || strcmp(name, text(&change, "commandName"))) return;
    const char *key = !strcmp(phase, "succeeded") ? "writeConcernError.code" : "code";
    bson_iter_t it, code;
    if (!bson_iter_init(&it, reply) || !bson_iter_find_descendant(&it, key, &code) ||
        !BSON_ITER_HOLDS_INT32(&code) || bson_iter_int32(&code) != 91) return;
    subdoc(&change, "command", &command);
    if (strcmp(text(&command, "configureFailPoint"), "failCommand")) exit(2);
    monitor->after_attempt = NULL;
    bson_error_t error = {0};
    bson_t result;
    bool ok = mongoc_client_command_simple(monitor->retry_control, "admin", &command, NULL, &result, &error);
    BSON_APPEND_BOOL(row, "configured", ok);
    BSON_APPEND_DOCUMENT(row, "controlReply", &result);
    bson_destroy(&result);
}

static void attempt(monitor_t *monitor, const char *phase, const char *name, int64_t request_id,
                    uint32_t server_id, const bson_t *reply, const mongoc_apm_command_failed_t *failure,
                    const mongoc_host_list_t *host) {
    if ((!monitor->attempts && !monitor->router) || !monitor->metadata) return;
    bson_t row = BSON_INITIALIZER;
    BSON_APPEND_UTF8(&row, "phase", phase);
    BSON_APPEND_UTF8(&row, "commandName", name);
    BSON_APPEND_INT64(&row, "requestId", request_id);
    if (monitor->attempt_members) {
        if (!host || strcmp(host->host, "localhost") || server_id > INT32_MAX) exit(2);
        BSON_APPEND_UTF8(&row, "host", host->host_and_port);
        BSON_APPEND_INT32(&row, "server", (int32_t)server_id);
    }
    if (monitor->attempt_ports) {
        if (!host || strcmp(host->host, "127.0.0.1")) exit(2);
        BSON_APPEND_INT32(&row, "port", host->port);
    }
    if (failure && monitor->attempt_errors) {
        bson_error_t error = {0};
        mongoc_apm_command_failed_get_error(failure, &error);
        BSON_APPEND_BOOL(&row, "streamSocket",
                         error.domain == MONGOC_ERROR_STREAM && error.code == MONGOC_ERROR_STREAM_SOCKET);
    }
    if (monitor->router) {
        bson_iter_t token;
        BSON_APPEND_INT64(&row, "server", server_id);
        if (reply && bson_iter_init_find(&token, reply, "recoveryToken")) {
            bson_append_iter(&row, NULL, 0, &token);
        }
    }
    if (reply && !strcmp(phase, "failed")) BSON_APPEND_DOCUMENT(&row, "failure", reply);
    else if (reply && monitor->server_replies) BSON_APPEND_DOCUMENT(&row, "reply", reply);
    else if (reply && monitor->cursor) cursor_metadata(reply, &row);
    retry_control(monitor, phase, name, reply, &row);
    append_doc(monitor->metadata, monitor->metadata_count++, &row);
    bson_destroy(&row);
}

static void failed(const mongoc_apm_command_failed_t *event) {
    monitor_t *monitor = mongoc_apm_command_failed_get_context(event);
    if (monitor->decryption_events && monitor->metadata &&
        !strcmp(mongoc_apm_command_failed_get_command_name(event), "aggregate")) {
        bson_t row = BSON_INITIALIZER;
        bson_error_t error = {0};
        mongoc_apm_command_failed_get_error(event, &error);
        BSON_APPEND_UTF8(&row, "phase", "failed");
        BSON_APPEND_BOOL(&row, "server", error.domain == MONGOC_ERROR_SERVER);
        BSON_APPEND_BOOL(&row, "streamSocket", error.domain == MONGOC_ERROR_STREAM &&
                         error.code == MONGOC_ERROR_STREAM_SOCKET);
        BSON_APPEND_INT32(&row, "code", (int32_t)error.code);
        append_doc(monitor->metadata, monitor->metadata_count++, &row);
        bson_destroy(&row);
    }
    if (monitor->checkout_failures && !strcmp(mongoc_apm_command_failed_get_command_name(event), "getMore")) {
        bson_t row = BSON_INITIALIZER;
        const bson_t *reply = mongoc_apm_command_failed_get_reply(event);
        BSON_APPEND_INT64(&row, "requestId", mongoc_apm_command_failed_get_request_id(event));
        if (reply) BSON_APPEND_DOCUMENT(&row, "reply", reply);
        append_doc(monitor->checkout_failures, monitor->checkout_count++, &row);
        bson_destroy(&row);
    }
    attempt(monitor, "failed",
            mongoc_apm_command_failed_get_command_name(event), mongoc_apm_command_failed_get_request_id(event),
            mongoc_apm_command_failed_get_server_id(event), mongoc_apm_command_failed_get_reply(event), event,
            monitor->attempt_ports || monitor->attempt_members ? mongoc_apm_command_failed_get_host(event) : NULL);
}

static void record_started(const mongoc_apm_command_started_t *event, const char *pool) {
    monitor_t *monitor = mongoc_apm_command_started_get_context(event);
    attempt(monitor, "started", mongoc_apm_command_started_get_command_name(event),
            mongoc_apm_command_started_get_request_id(event), mongoc_apm_command_started_get_server_id(event), NULL, NULL,
            monitor->attempt_ports || monitor->attempt_members ? mongoc_apm_command_started_get_host(event) : NULL);
    if (monitor->events) {
        bson_t row = BSON_INITIALIZER;
        BSON_APPEND_UTF8(&row, "name", mongoc_apm_command_started_get_command_name(event));
        BSON_APPEND_UTF8(&row, "database", mongoc_apm_command_started_get_database_name(event));
        BSON_APPEND_DOCUMENT(&row, "command", mongoc_apm_command_started_get_command(event));
        if (pool) BSON_APPEND_UTF8(&row, "pool", pool);
        if (monitor->operation) {
            BSON_APPEND_INT64(&row, "operationId", mongoc_apm_command_started_get_operation_id(event));
        }
        if (monitor->selected) {
            BSON_APPEND_INT64(&row, "server", mongoc_apm_command_started_get_server_id(event));
        }
        if (monitor->watch_target) {
            const mongoc_host_list_t *host = mongoc_apm_command_started_get_host(event);
            uint32_t server = mongoc_apm_command_started_get_server_id(event);
            if (monitor->selected || !host || server > INT32_MAX) exit(2);
            BSON_APPEND_UTF8(&row, "host", host->host_and_port);
            BSON_APPEND_INT32(&row, "server", (int32_t)server);
            if (monitor->cursor_service) {
                const bson_oid_t *service = mongoc_apm_command_started_get_service_id(event);
                if (service) BSON_APPEND_OID(&row, "service", service);
                else BSON_APPEND_NULL(&row, "service");
                BSON_APPEND_INT64(&row, "connection", mongoc_apm_command_started_get_server_connection_id_int64(event));
            }
        }
        if (monitor->checkout_failures && !monitor->checkout_count &&
            !strcmp(mongoc_apm_command_started_get_command_name(event), "getMore")) {
            BSON_APPEND_INT64(&row, "requestId", mongoc_apm_command_started_get_request_id(event));
        }
        append_doc(monitor->events, monitor->count++, &row);
        bson_destroy(&row);
    }
}

static void started(const mongoc_apm_command_started_t *event) {
    record_started(event, NULL);
}

#ifdef MONGODB_ENCRYPTION_ADAPTER
static void application_started(const mongoc_apm_command_started_t *event) {
    record_started(event, "application");
}

static void key_started(const mongoc_apm_command_started_t *event) {
    record_started(event, "vault");
}

bool monitor_vault_pool(mongoc_client_pool_t *pool, void *monitor, bool keys) {
    mongoc_apm_callbacks_t *callbacks = mongoc_apm_callbacks_new();
    mongoc_apm_set_command_started_cb(callbacks, keys ? key_started : application_started);
    bool ok = mongoc_client_pool_set_apm_callbacks(pool, callbacks, monitor);
    mongoc_apm_callbacks_destroy(callbacks);
    return ok;
}
#endif

static void cursor_metadata(const bson_t *reply, bson_t *fields) {
    bson_iter_t it, cursor;
    if (!bson_iter_init_find(&it, reply, "cursor") || !BSON_ITER_HOLDS_DOCUMENT(&it) ||
        !bson_iter_recurse(&it, &cursor)) {
        return;
    }
    while (bson_iter_next(&cursor)) {
        const char *key = bson_iter_key(&cursor);
        if (!strcmp(key, "id") || !strcmp(key, "postBatchResumeToken") || !strcmp(key, "ns")) {
            bson_append_iter(fields, NULL, 0, &cursor);
        } else if ((!strcmp(key, "firstBatch") || !strcmp(key, "nextBatch")) &&
                   BSON_ITER_HOLDS_ARRAY(&cursor)) {
            bson_iter_t batch;
            if (bson_iter_recurse(&cursor, &batch)) {
                int32_t count = 0;
                while (bson_iter_next(&batch)) {
                    ++count;
                }
                BSON_APPEND_INT32(fields, "count", count);
            }
        }
    }
}

static void succeeded(const mongoc_apm_command_succeeded_t *event) {
    monitor_t *monitor = mongoc_apm_command_succeeded_get_context(event);
    if (monitor->attempts || monitor->router) {
        attempt(monitor, "succeeded", mongoc_apm_command_succeeded_get_command_name(event),
                mongoc_apm_command_succeeded_get_request_id(event), mongoc_apm_command_succeeded_get_server_id(event),
                mongoc_apm_command_succeeded_get_reply(event), NULL,
                monitor->attempt_ports || monitor->attempt_members ? mongoc_apm_command_succeeded_get_host(event) : NULL);
        return;
    }
    if (!monitor->metadata) {
        return;
    }
    if (monitor->decryption_events) {
        /* Only retain the aggregate completion. Key vault replies are never part of this observation. */
        if (!strcmp(mongoc_apm_command_succeeded_get_command_name(event), "aggregate")) {
            bson_t row = BSON_INITIALIZER;
            BSON_APPEND_UTF8(&row, "phase", "succeeded");
            BSON_APPEND_DOCUMENT(&row, "reply", mongoc_apm_command_succeeded_get_reply(event));
            append_doc(monitor->metadata, monitor->metadata_count++, &row);
            bson_destroy(&row);
        }
        return;
    }
    if (monitor->cursor && !strcmp(mongoc_apm_command_succeeded_get_command_name(event), "killCursors")) {
        return;
    }
    const bson_t *reply = mongoc_apm_command_succeeded_get_reply(event);
    bson_t fields = BSON_INITIALIZER;
    bson_iter_t it;
    if (monitor->cursor) {
        cursor_metadata(reply, &fields);
    } else if (monitor->snapshot) {
        bson_iter_t nested;
        if (bson_iter_init_find(&it, reply, "cursor") && BSON_ITER_HOLDS_DOCUMENT(&it) &&
            bson_iter_recurse(&it, &nested) && bson_iter_find(&nested, "atClusterTime")) {
            BSON_APPEND_UTF8(&fields, "path", "cursor.atClusterTime");
            bson_append_iter(&fields, "time", -1, &nested);
        } else if (bson_iter_init_find(&it, reply, "atClusterTime")) {
            BSON_APPEND_UTF8(&fields, "path", "atClusterTime");
            bson_append_iter(&fields, "time", -1, &it);
        }
    } else if (monitor->server_replies) {
        BSON_APPEND_UTF8(&fields, "name", mongoc_apm_command_succeeded_get_command_name(event));
        BSON_APPEND_DOCUMENT(&fields, "reply", reply);
    } else if (monitor->write_result) {
        bson_t counts = BSON_INITIALIZER;
        const char *keys[] = {"ok", "n", "nErrors", "nMatched", "nModified"};
        for (size_t i = 0; i < sizeof(keys) / sizeof(keys[0]); i++) {
            if (bson_iter_init_find(&it, reply, keys[i])) bson_append_iter(&counts, NULL, 0, &it);
        }
        BSON_APPEND_UTF8(&fields, "name", mongoc_apm_command_succeeded_get_command_name(event));
        BSON_APPEND_DOCUMENT(&fields, "reply", &counts);
        bson_destroy(&counts);
    } else {
        if (bson_iter_init_find(&it, reply, "operationTime")) {
            bson_append_iter(&fields, NULL, 0, &it);
        }
        if (bson_iter_init_find(&it, reply, "$clusterTime")) {
            bson_append_iter(&fields, NULL, 0, &it);
        }
    }
    append_doc(monitor->metadata, monitor->metadata_count++, &fields);
    bson_destroy(&fields);
}

const char *text(const bson_t *req, const char *name) {
    bson_iter_t it;
    if (!bson_iter_init_find(&it, req, name) || !BSON_ITER_HOLDS_UTF8(&it)) {
        fprintf(stderr, "Missing adapter argument %s\n", name);
        exit(2);
    }
    return bson_iter_utf8(&it, NULL);
}

void subdoc(const bson_t *req, const char *name, bson_t *out) {
    bson_iter_t it;
    uint32_t length;
    const uint8_t *data;
    if (!bson_iter_init_find(&it, req, name)) {
        bson_init(out);
        return;
    }
    if (BSON_ITER_HOLDS_ARRAY(&it)) {
        bson_iter_array(&it, &length, &data);
    } else if (BSON_ITER_HOLDS_DOCUMENT(&it)) {
        bson_iter_document(&it, &length, &data);
    } else {
        exit(2);
    }
    if (!bson_init_static(out, data, length)) {
        exit(2);
    }
}

static bool insert_many(mongoc_collection_t *coll, const bson_t *req, const bson_t *opts,
                        bson_t *reply, bson_error_t *error) {
    bson_t docs;
    subdoc(req, "documents", &docs);
    size_t n = bson_count_keys(&docs);
    /* insert_many requires a non-null array even for an empty logical input. */
    const size_t capacity = n ? n : 1;
    const bson_t **items = bson_malloc0(capacity * sizeof *items);
    bson_t *views = bson_aligned_alloc0(BSON_ALIGNOF(bson_t), capacity * sizeof *views);
    bson_iter_t it;
    bson_iter_init(&it, &docs);
    size_t i = 0;
    while (bson_iter_next(&it)) {
        uint32_t length;
        const uint8_t *data;
        if (!BSON_ITER_HOLDS_DOCUMENT(&it)) {
            exit(2);
        }
        bson_iter_document(&it, &length, &data);
        if (!bson_init_static(&views[i], data, length)) {
            exit(2);
        }
        items[i] = &views[i];
        ++i;
    }
    bool ok = mongoc_collection_insert_many(coll, items, n, opts, reply, error);
    for (i = 0; i < n; ++i) {
        bson_destroy(&views[i]);
    }
    bson_free(views);
    bson_free(items);
    bson_destroy(&docs);
    return ok;
}

void owner_preference(mongoc_collection_t *coll, mongoc_database_t *db, const bson_t *req) {
    if (!bson_has_field(req, "ownerPreference")) return;
    bson_t option;
    bson_iter_t it;
    subdoc(req, "ownerPreference", &option);
    if (!!coll == !!db || bson_count_keys(&option) != 2 ||
        strcmp(text(&option, "mode"), "secondaryPreferred") ||
        !bson_iter_init_find(&it, &option, "maxStalenessSeconds") || !BSON_ITER_HOLDS_INT32(&it)) exit(2);
    mongoc_read_prefs_t *rp = mongoc_read_prefs_new(MONGOC_READ_SECONDARY_PREFERRED);
    mongoc_read_prefs_set_max_staleness_seconds(rp, bson_iter_int32(&it));
    if (!mongoc_read_prefs_is_valid(rp)) exit(2);
    if (coll) mongoc_collection_set_read_prefs(coll, rp);
    else mongoc_database_set_read_prefs(db, rp);
    mongoc_read_prefs_destroy(rp);
    bson_destroy(&option);
}

void collection_concern(mongoc_collection_t *coll, const bson_t *req, bson_t *out) {
    if (!bson_has_field(req, "collectionWriteConcern")) return;
    bson_t option;
    bson_iter_t it;
    subdoc(req, "collectionWriteConcern", &option);
    mongoc_write_concern_t *wc = mongoc_write_concern_new();
    if (bson_empty(&option)) {
        if (!mongoc_write_concern_is_default(wc)) exit(2);
    } else if (bson_count_keys(&option) != 1 || !bson_iter_init_find(&it, &option, "w")) {
        exit(2);
    } else if (BSON_ITER_HOLDS_INT32(&it) && (bson_iter_int32(&it) == 0 || bson_iter_int32(&it) == 1)) {
        mongoc_write_concern_set_w(wc, bson_iter_int32(&it));
    } else if (BSON_ITER_HOLDS_UTF8(&it) && !strcmp(bson_iter_utf8(&it, NULL), "majority")) {
        mongoc_write_concern_set_wmajority(wc, 0);
    } else {
        exit(2);
    }
    mongoc_collection_set_write_concern(coll, wc);
    mongoc_write_concern_destroy(wc);
    const mongoc_write_concern_t *current = mongoc_collection_get_write_concern(coll);
    if (!current) exit(2);
    BSON_APPEND_BOOL(out, "acknowledged", mongoc_write_concern_is_acknowledged(current));
    bson_destroy(&option);
}

void command_issue(bson_t *out, const bson_error_t *error) {
    bson_t issue;
    BSON_APPEND_DOCUMENT_BEGIN(out, "error", &issue);
    BSON_APPEND_UTF8(&issue, "domain", error->domain == MONGOC_ERROR_COMMAND ? "command" : "other");
    BSON_APPEND_BOOL(&issue, "invalidArgument", error->code == MONGOC_ERROR_COMMAND_INVALID_ARG);
    BSON_APPEND_UTF8(&issue, "message", error->message);
    bson_append_document_end(out, &issue);
}

bool drain_rows(mongoc_cursor_t *cursor, bson_t *output, bson_error_t *error) {
    bson_t array = BSON_INITIALIZER;
    const bson_t *row;
    uint32_t count = 0;
    while (mongoc_cursor_next(cursor, &row)) {
        append_doc(&array, count++, row);
    }
    BSON_APPEND_ARRAY(output, "rows", &array);
    bson_destroy(&array);
    const bson_t *error_reply = NULL;
    bool ok = !mongoc_cursor_error_document(cursor, error, &error_reply);
    if (!ok && error_reply) BSON_APPEND_DOCUMENT(output, "errorReply", error_reply);
    return ok;
}

bool drain(mongoc_cursor_t *cursor, bson_t *output, bson_error_t *error) {
    bool ok = drain_rows(cursor, output, error);
    mongoc_cursor_destroy(cursor);
    return ok;
}

static bool find_modify(mongoc_collection_t *coll, const bson_t *req, const bson_t *filter,
                        const bson_t *update, const bson_t *extra, bson_t *reply, bson_error_t *error) {
    mongoc_find_and_modify_opts_t *opts = mongoc_find_and_modify_opts_new();
    mongoc_find_and_modify_flags_t flags = MONGOC_FIND_AND_MODIFY_NONE;
    if (bson_has_field(req, "remove")) flags |= MONGOC_FIND_AND_MODIFY_REMOVE;
    if (bson_has_field(req, "upsert")) flags |= MONGOC_FIND_AND_MODIFY_UPSERT;
    if (bson_has_field(req, "new")) flags |= MONGOC_FIND_AND_MODIFY_RETURN_NEW;
    bson_t sort, fields;
    subdoc(req, "sort", &sort);
    subdoc(req, "fields", &fields);
    if (!mongoc_find_and_modify_opts_set_flags(opts, flags) ||
        (bson_has_field(req, "update") && !mongoc_find_and_modify_opts_set_update(opts, update)) ||
        (bson_has_field(req, "sort") && !mongoc_find_and_modify_opts_set_sort(opts, &sort)) ||
        (bson_has_field(req, "fields") && !mongoc_find_and_modify_opts_set_fields(opts, &fields)) ||
        !mongoc_find_and_modify_opts_append(opts, extra)) {
        fprintf(stderr, "Could not set find and modify options\n");
        exit(2);
    }
    bool ok = mongoc_collection_find_and_modify_with_opts(coll, filter, opts, reply, error);
    mongoc_find_and_modify_opts_destroy(opts);
    bson_destroy(&fields);
    bson_destroy(&sort);
    return ok;
}

mongoc_server_api_t *read_api_options(const bson_t *req) {
    bson_t config;
    subdoc(req, "serverApi", &config);
    mongoc_server_api_version_t version;
    if (!mongoc_server_api_version_from_string(text(&config, "version"), &version)) {
        exit(2);
    }
    mongoc_server_api_t *api = mongoc_server_api_new(version);
    bson_iter_t it;
    if (bson_iter_init_find(&it, &config, "strict")) {
        mongoc_server_api_strict(api, bson_iter_bool(&it));
    }
    if (bson_iter_init_find(&it, &config, "deprecationErrors")) {
        mongoc_server_api_deprecation_errors(api, bson_iter_bool(&it));
    }
    bson_destroy(&config);
    return api;
}

static void configure_api(mongoc_client_t *client, const bson_t *req, bson_t *output) {
    mongoc_server_api_t *api = read_api_options(req);
    bson_error_t error = {0};
    bool ok = mongoc_client_set_server_api(client, api, &error);
    BSON_APPEND_BOOL(output, "success", ok);
    if (!ok) {
        bson_t issue = BSON_INITIALIZER;
        BSON_APPEND_BOOL(&issue, "alreadySet", error.domain == MONGOC_ERROR_CLIENT &&
                         error.code == MONGOC_ERROR_CLIENT_API_ALREADY_SET);
        BSON_APPEND_UTF8(&issue, "message", error.message);
        BSON_APPEND_DOCUMENT(output, "error", &issue);
        bson_destroy(&issue);
    }
    mongoc_server_api_destroy(api);
}

static bool write_flag(const bson_t *req, const char *key) {
    bson_iter_t it;
    if (!bson_iter_init_find(&it, req, key) || !BSON_ITER_HOLDS_BOOL(&it)) exit(2);
    return bson_iter_bool(&it);
}

static void invoke(mongoc_client_t *client, mongoc_client_session_t **session,
                   settings_slot_t settings[2], const bson_t *req, bson_t *output) {
    const char *api = text(req, "api");
    if (invoke_session(client, session, settings, req, output)) {
        return;
    }
    bool session_write = !strcmp(api, "mongoc_client_write_command_with_opts") && bson_has_field(req, "useSession");
    if (!strcmp(api, "mongoc_client_command_with_opts") || session_write) {
        bson_t cmd, reply;
        bson_t options = BSON_INITIALIZER;
        bson_error_t error = {0};
        subdoc(req, "command", &cmd);
        if (bson_has_field(req, "useSession") &&
            (!*session || !mongoc_client_session_append(*session, &options, &error))) {
            exit(2);
        }
        bool ok = session_write
            ? mongoc_client_write_command_with_opts(client, text(req, "database"), &cmd, &options, &reply, &error)
            : mongoc_client_command_with_opts(client, text(req, "database"), &cmd, NULL, &options, &reply, &error);
        BSON_APPEND_BOOL(output, "success", ok);
        BSON_APPEND_DOCUMENT(output, "reply", &reply);
        if (!ok) {
            bson_t issue = BSON_INITIALIZER;
            const char *domain = error.domain == MONGOC_ERROR_COMMAND ? "command" :
                                 error.domain == MONGOC_ERROR_QUERY ? "query" :
                                 error.domain == MONGOC_ERROR_SERVER ? "server" : "other";
            BSON_APPEND_UTF8(&issue, "domain", domain);
            BSON_APPEND_INT32(&issue, "code", (int32_t)error.code);
            BSON_APPEND_BOOL(&issue, "invalidArgument", error.code == MONGOC_ERROR_COMMAND_INVALID_ARG);
            BSON_APPEND_UTF8(&issue, "message", error.message);
            BSON_APPEND_DOCUMENT(output, "error", &issue);
            bson_destroy(&issue);
        }
        bson_destroy(&reply);
        bson_destroy(&cmd);
        bson_destroy(&options);
        return;
    }
    if (!strcmp(api, "mongoc_client_append_metadata")) {
        const char *version = bson_has_field(req, "version") ? text(req, "version") : NULL;
        const char *platform = bson_has_field(req, "platform") ? text(req, "platform") : NULL;
        bool ok = mongoc_client_append_metadata(client, text(req, "name"), version, platform);
        BSON_APPEND_BOOL(output, "success", ok);
        return;
    }
    if (!strcmp(api, "mongoc_client_set_appname")) {
        bool ok = mongoc_client_set_appname(client, text(req, "appName"));
        BSON_APPEND_BOOL(output, "success", ok);
        return;
    }
    if (!strcmp(api, "mongoc_client_set_server_api")) {
        configure_api(client, req, output);
        return;
    }
    if (!strcmp(api, "mongoc_client_write_command_with_opts") && bson_has_field(req, "afterAttempt")) {
        bson_t command, reply;
        bson_error_t error = {0};
        subdoc(req, "command", &command);
        if (bson_has_field(req, "w") || !bson_has_field(&command, "insert")) exit(2);
        bool ok = mongoc_client_write_command_with_opts(client, text(req, "database"), &command, NULL,
                                                        &reply, &error);
        BSON_APPEND_BOOL(output, "success", ok);
        BSON_APPEND_DOCUMENT(output, "reply", &reply);
        if (!ok) {
            bson_t issue = BSON_INITIALIZER;
            BSON_APPEND_INT32(&issue, "code", (int32_t) error.code);
            BSON_APPEND_BOOL(&issue, "writeConcern", error.domain == MONGOC_ERROR_WRITE_CONCERN);
            BSON_APPEND_UTF8(&issue, "message", error.message);
            BSON_APPEND_DOCUMENT(output, "error", &issue);
            bson_destroy(&issue);
        }
        bson_destroy(&reply);
        bson_destroy(&command);
        return;
    }
    if (!strcmp(api, "mongoc_client_set_write_concern") ||
        !strcmp(api, "mongoc_write_concern_append") ||
        !strcmp(api, "mongoc_client_write_command_with_opts")) {
        bson_iter_t it;
        if (!bson_iter_init_find(&it, req, "w") || !BSON_ITER_HOLDS_INT32(&it)) {
            exit(2);
        }
        mongoc_write_concern_t *wc = mongoc_write_concern_new();
        mongoc_write_concern_set_w(wc, bson_iter_int32(&it));
        if (!strcmp(api, "mongoc_client_set_write_concern")) {
            mongoc_client_set_write_concern(client, wc);
        } else {
            bson_t options = BSON_INITIALIZER;
            bool appended = mongoc_write_concern_append(wc, &options);
            if (!strcmp(api, "mongoc_write_concern_append")) {
                BSON_APPEND_BOOL(output, "success", appended);
                BSON_APPEND_DOCUMENT(output, "options", &options);
            } else {
                if (!appended) {
                    exit(2);
                }
                bson_t command, reply;
                bson_error_t error = {0};
                subdoc(req, "command", &command);
                bool ok = mongoc_client_write_command_with_opts(client, text(req, "database"),
                                                                 &command, &options, &reply, &error);
                BSON_APPEND_BOOL(output, "success", ok);
                BSON_APPEND_DOCUMENT(output, "reply", &reply);
                if (!ok) {
                    BSON_APPEND_UTF8(output, "error", error.message);
                }
                bson_destroy(&reply);
                bson_destroy(&command);
            }
            bson_destroy(&options);
        }
        mongoc_write_concern_destroy(wc);
        return;
    }
    if (!strcmp(api, "mongoc_client_get_write_concern")) {
        const mongoc_write_concern_t *wc = mongoc_client_get_write_concern(client);
        BSON_APPEND_INT32(output, "w", mongoc_write_concern_get_w(wc));
        return;
    }
    if (!strcmp(api, "mongoc_bulkwrite_execute")) {
        invoke_bulk(client, *session, req, output);
        return;
    }
    if (invoke_database_helper(client, req, output)) {
        return;
    }
    const bool database_write = !strcmp(api, "mongoc_database_write_command_with_opts");
    if (!strcmp(api, "mongoc_client_command_simple") || !strcmp(api, "mongoc_database_command_simple") ||
        database_write) {
        bson_t cmd, reply;
        bson_error_t error = {0};
        subdoc(req, "command", &cmd);
        const bool database = database_write || !strcmp(api, "mongoc_database_command_simple");
        bool ok;
        if (database) {
            mongoc_database_t *db = mongoc_client_get_database(client, text(req, "database"));
            if (!database_write && bson_has_field(req, "compareInput")) {
                /* A writable caller-owned copy and an untouched baseline from the request. */
                bson_t *body = bson_copy(&cmd);
                ok = mongoc_database_command_simple(db, body, NULL, &reply, &error);
                BSON_APPEND_BOOL(output, "unchanged", bson_equal(body, &cmd));
                bson_destroy(body);
            } else {
                ok = database_write ? mongoc_database_write_command_with_opts(db, &cmd, NULL, &reply, &error)
                                    : mongoc_database_command_simple(db, &cmd, NULL, &reply, &error);
            }
            mongoc_database_destroy(db);
        } else if (bson_has_field(req, "failPointControl")) {
            const char *point = text(&cmd, "configureFailPoint");
            if (strcmp(text(req, "database"), "admin") ||
                (strcmp(point, "failCommand") && strcmp(point, "onPrimaryTransactionalWrite") &&
                 strcmp(point, "failGetMoreAfterCursorCheckout"))) {
                exit(2);
            }
            mongoc_read_prefs_t *primary = mongoc_read_prefs_new(MONGOC_READ_PRIMARY);
            ok = mongoc_client_command_simple(client, "admin", &cmd, primary, &reply, &error);
            mongoc_read_prefs_destroy(primary);
        } else {
            ok = mongoc_client_command_simple(client, text(req, "database"), &cmd, NULL, &reply, &error);
        }
        BSON_APPEND_BOOL(output, "success", ok);
        BSON_APPEND_DOCUMENT(output, "reply", &reply);
        if (!ok && database) {
            bson_t issue = BSON_INITIALIZER;
            if (bson_has_field(req, "section") && bson_has_field(req, "observeAttempts")) {
                BSON_APPEND_BOOL(&issue, "invalidReply", error.domain == MONGOC_ERROR_PROTOCOL &&
                                                           error.code == MONGOC_ERROR_PROTOCOL_INVALID_REPLY);
            }
            if (bson_has_field(req, "loginCase")) {
                BSON_APPEND_BOOL(&issue, "authenticationError", error.domain == MONGOC_ERROR_CLIENT &&
                                                               error.code == MONGOC_ERROR_CLIENT_AUTHENTICATE);
            }
            if (bson_has_field(req, "ocspFixture")) {
                BSON_APPEND_BOOL(&issue, "selectionFailure", error.domain == MONGOC_ERROR_SERVER_SELECTION &&
                                                            error.code == MONGOC_ERROR_SERVER_SELECTION_FAILURE);
                BSON_APPEND_BOOL(&issue, "revoked", revoked_certificate);
                BSON_APPEND_BOOL(&issue, "requiredStaple", required_staple);
            }
            if (bson_has_field(req, "observeBalance")) {
                BSON_APPEND_BOOL(&issue, "invalidLoadBalancer", error.domain == MONGOC_ERROR_CLIENT &&
                                                               error.code == MONGOC_ERROR_CLIENT_INVALID_LOAD_BALANCER);
            }
            BSON_APPEND_UTF8(&issue, "domain", error.domain == MONGOC_ERROR_SERVER ? "server" : "other");
            BSON_APPEND_INT32(&issue, "code", (int32_t)error.code);
            BSON_APPEND_UTF8(&issue, "message", error.message);
            BSON_APPEND_DOCUMENT(output, "error", &issue);
            bson_destroy(&issue);
        } else if (!ok) {
            BSON_APPEND_UTF8(output, "error", error.message);
        }
        bson_destroy(&reply);
        bson_destroy(&cmd);
        return;
    }
    const char *db = bson_has_field(req, "database") ? text(req, "database") : "contract";
    mongoc_database_t *parent = NULL;
    mongoc_collection_t *coll;
    if (bson_has_field(req, "viaDatabase")) {
        if (!bson_has_field(req, "checkNames")) exit(2);
        parent = mongoc_client_get_database(client, db);
        if (!parent) exit(2);
        BSON_APPEND_UTF8(output, "databaseName", mongoc_database_get_name(parent));
        coll = mongoc_database_get_collection(parent, text(req, "collection"));
    } else {
        coll = mongoc_client_get_collection(client, db, text(req, "collection"));
    }
    if (bson_has_field(req, "checkNames")) {
        if (!coll) exit(2);
        BSON_APPEND_UTF8(output, "collectionName", mongoc_collection_get_name(coll));
    }
    collection_concern(coll, req, output);
    if (bson_has_field(req, "secondaryTag")) {
        bson_t tag;
        subdoc(req, "secondaryTag", &tag);
        mongoc_read_prefs_t *prefs = mongoc_read_prefs_new(MONGOC_READ_SECONDARY);
        mongoc_read_prefs_add_tag(prefs, &tag);
        if (!mongoc_read_prefs_is_valid(prefs)) exit(2);
        mongoc_collection_set_read_prefs(coll, prefs);
        mongoc_read_prefs_destroy(prefs);
        bson_destroy(&tag);
    }
    if (bson_has_field(req, "collectionReadConcern") || bson_has_field(req, "defaultCollectionReadConcern")) {
        mongoc_read_concern_t *rc = mongoc_read_concern_new();
        if (bson_has_field(req, "defaultCollectionReadConcern")) {
            if (bson_has_field(req, "collectionReadConcern") || !mongoc_read_concern_is_default(rc)) exit(2);
        } else if (!mongoc_read_concern_set_level(rc, text(req, "collectionReadConcern"))) {
            exit(2);
        }
        mongoc_collection_set_read_concern(coll, rc);
        mongoc_read_concern_destroy(rc);
    }
    bson_t filter, opts, doc, update;
    subdoc(req, "filter", &filter);
    if (bson_has_field(req, "useSession")) {
        bson_t view;
        subdoc(req, "opts", &view);
        bson_copy_to(&view, &opts);
        bson_destroy(&view);
        if (!*session || !mongoc_client_session_append(*session, &opts, NULL)) {
            exit(2);
        }
    } else {
        subdoc(req, "opts", &opts);
    }
    subdoc(req, "document", &doc);
    subdoc(req, "update", &update);
    bson_error_t error = {0};
    bool ok;
    if (invoke_catalog(client, coll, req, &opts, output, &error, &ok, settings)) {
        /* The catalog helper has already recorded its result. */
    } else if (!strcmp(api, "mongoc_collection_insert")) {
        ok = mongoc_collection_insert(coll, MONGOC_INSERT_NONE, &doc, NULL, &error);
    } else if (!strcmp(api, "mongoc_collection_update")) {
        mongoc_update_flags_t flags = MONGOC_UPDATE_NONE;
        if (write_flag(req, "multi")) flags |= MONGOC_UPDATE_MULTI_UPDATE;
        if (write_flag(req, "upsert")) flags |= MONGOC_UPDATE_UPSERT;
        ok = mongoc_collection_update(coll, flags, &filter, &update, NULL, &error);
    } else if (!strcmp(api, "mongoc_collection_remove")) {
        mongoc_remove_flags_t flags = write_flag(req, "single") ? MONGOC_REMOVE_SINGLE_REMOVE : MONGOC_REMOVE_NONE;
        ok = mongoc_collection_remove(coll, flags, &filter, NULL, &error);
    } else if (!strcmp(api, "mongoc_collection_find_with_opts")) {
        ok = drain(mongoc_collection_find_with_opts(coll, &filter, &opts, NULL), output, &error);
    } else if (!strcmp(api, "mongoc_collection_aggregate")) {
        owner_preference(coll, NULL, req);
        bson_t pipeline;
        subdoc(req, "pipeline", &pipeline);
        ok = drain(mongoc_collection_aggregate(coll, MONGOC_QUERY_NONE, &pipeline, &opts, NULL),
                   output, &error);
        bson_destroy(&pipeline);
    } else if (!strcmp(api, "mongoc_collection_estimated_document_count")) {
        int64_t count = mongoc_collection_estimated_document_count(coll, &opts, NULL, NULL, &error);
        BSON_APPEND_INT64(output, "count", count);
        ok = count >= 0;
    } else if (!strcmp(api, "mongoc_collection_count_documents")) {
        bson_t reply;
        bson_t *observed = bson_has_field(req, "observeRouter") ? &reply : NULL;
        int64_t count = mongoc_collection_count_documents(coll, &filter, &opts, NULL, observed, &error);
        BSON_APPEND_INT64(output, "count", count);
        if (observed) {
            BSON_APPEND_DOCUMENT(output, "reply", observed);
            bson_destroy(observed);
        }
        ok = count >= 0;
    } else {
        bson_t reply;
        if (!strcmp(api, "mongoc_collection_find_and_modify")) {
            bson_t sort, fields;
            subdoc(req, "sort", &sort);
            subdoc(req, "fields", &fields);
            bool remove = bson_has_field(req, "remove");
            if (remove == bson_has_field(req, "update")) exit(2);
            ok = mongoc_collection_find_and_modify(coll, &filter, bson_has_field(req, "sort") ? &sort : NULL,
                    remove ? NULL : &update, bson_has_field(req, "fields") ? &fields : NULL, remove,
                    bson_has_field(req, "upsert"), bson_has_field(req, "new"), &reply, &error);
            bson_destroy(&fields);
            bson_destroy(&sort);
        } else if (!strcmp(api, "mongoc_collection_find_and_modify_with_opts")) {
            bson_iter_t it;
            if (bson_iter_init_find(&it, req, "modifySlot")) {
                if (!BSON_ITER_HOLDS_INT32(&it) || bson_iter_int32(&it) < 0 ||
                    bson_iter_int32(&it) > 1 || !settings[bson_iter_int32(&it)].modify) {
                    exit(2);
                }
                ok = mongoc_collection_find_and_modify_with_opts(
                    coll, &filter, settings[bson_iter_int32(&it)].modify, &reply, &error);
            } else {
                ok = find_modify(coll, req, &filter, &update, &opts, &reply, &error);
            }
        } else if (!strcmp(api, "mongoc_collection_command_with_opts")) {
            bson_t command;
            subdoc(req, "command", &command);
            owner_preference(coll, NULL, req);
            ok = mongoc_collection_command_with_opts(coll, &command, NULL, &opts, &reply, &error);
            bson_destroy(&command);
        } else if (!strcmp(api, "mongoc_collection_command_simple")) {
            bson_t command;
            subdoc(req, "command", &command);
            ok = mongoc_collection_command_simple(coll, &command, NULL, &reply, &error);
            bson_destroy(&command);
        } else if (!strcmp(api, "mongoc_collection_read_command_with_opts")) {
            bson_t command;
            subdoc(req, "command", &command);
            ok = mongoc_collection_read_command_with_opts(coll, &command, NULL, &opts, &reply, &error);
            bson_destroy(&command);
        } else if (!strcmp(api, "mongoc_collection_write_command_with_opts")) {
            bson_t command;
            subdoc(req, "command", &command);
            ok = mongoc_collection_write_command_with_opts(coll, &command, &opts, &reply, &error);
            bson_destroy(&command);
        } else if (!strcmp(api, "mongoc_collection_insert_one")) {
            if (bson_has_field(req, "pinOverloadJitter")) {
                if (!bson_has_field(req, "observeAttempts") || *session) exit(2);
                pin_overload_jitter(client);
            }
            ok = mongoc_collection_insert_one(coll, &doc, &opts, &reply, &error);
        } else if (!strcmp(api, "mongoc_collection_insert_many")) {
            ok = insert_many(coll, req, &opts, &reply, &error);
        } else if (!strcmp(api, "mongoc_collection_update_one")) {
            ok = mongoc_collection_update_one(coll, &filter, &update, &opts, &reply, &error);
        } else if (!strcmp(api, "mongoc_collection_update_many")) {
            ok = mongoc_collection_update_many(coll, &filter, &update, &opts, &reply, &error);
        } else if (!strcmp(api, "mongoc_collection_replace_one")) {
            ok = mongoc_collection_replace_one(coll, &filter, &update, &opts, &reply, &error);
        } else if (!strcmp(api, "mongoc_collection_delete_one")) {
            ok = mongoc_collection_delete_one(coll, &filter, &opts, &reply, &error);
        } else if (!strcmp(api, "mongoc_collection_delete_many")) {
            ok = mongoc_collection_delete_many(coll, &filter, &opts, &reply, &error);
        } else {
            fprintf(stderr, "Unsupported adapter entry point %s\n", api);
            exit(2);
        }
        BSON_APPEND_DOCUMENT(output, "reply", &reply);
        bson_destroy(&reply);
    }
    BSON_APPEND_BOOL(output, "success", ok);
    if (!ok) {
        bson_t issue = BSON_INITIALIZER;
        const char *domain = error.domain == MONGOC_ERROR_SERVER ? "server" :
                             error.domain == MONGOC_ERROR_COLLECTION ? "collection" :
                             error.domain == MONGOC_ERROR_COMMAND ? "command" : "other";
        BSON_APPEND_UTF8(&issue, "domain", domain);
        BSON_APPEND_INT32(&issue, "code", (int32_t) error.code);
        BSON_APPEND_BOOL(&issue, "invalidArgument", error.code == MONGOC_ERROR_COMMAND_INVALID_ARG);
        if (!strcmp(api, "mongoc_collection_rename_with_opts") || bson_has_field(req, "checkNames")) {
            BSON_APPEND_BOOL(&issue, "invalidNamespace", error.domain == MONGOC_ERROR_NAMESPACE &&
                             error.code == MONGOC_ERROR_NAMESPACE_INVALID);
        }
        BSON_APPEND_BOOL(&issue, "streamSocket", error.domain == MONGOC_ERROR_STREAM &&
                         error.code == MONGOC_ERROR_STREAM_SOCKET);
        BSON_APPEND_BOOL(&issue, "writeConcern", error.domain == MONGOC_ERROR_WRITE_CONCERN);
        if (bson_has_field(req, "observeEncryptionError")) {
            BSON_APPEND_BOOL(&issue, "clientEncryptionError", error.domain == MONGOC_ERROR_CLIENT_SIDE_ENCRYPTION);
        }
        if (bson_has_field(req, "observeConnection")) {
            BSON_APPEND_BOOL(&issue, "streamConnect", error.domain == MONGOC_ERROR_STREAM &&
                                                      error.code == MONGOC_ERROR_STREAM_CONNECT);
        }
        if (bson_has_field(req, "oidcCheck") || bson_has_field(req, "authCheck")) {
            BSON_APPEND_BOOL(&issue, "clientAuthenticate", error.domain == MONGOC_ERROR_CLIENT &&
                                                         error.code == MONGOC_ERROR_CLIENT_AUTHENTICATE);
        }
        if (bson_has_field(req, "selectionCheck")) {
            BSON_APPEND_BOOL(&issue, "selectionFailure", error.domain == MONGOC_ERROR_SERVER_SELECTION &&
                                                        error.code == MONGOC_ERROR_SERVER_SELECTION_FAILURE);
        }
        BSON_APPEND_UTF8(&issue, "message", error.message);
        BSON_APPEND_DOCUMENT(output, "error", &issue);
        bson_destroy(&issue);
    }
    bson_destroy(&update);
    bson_destroy(&doc);
    bson_destroy(&opts);
    bson_destroy(&filter);
    mongoc_collection_destroy(coll);
    if (parent) mongoc_database_destroy(parent);
}

static bool monitor_client(mongoc_client_t *client, monitor_t *monitor, bool set_version) {
    mongoc_apm_callbacks_t *callbacks = mongoc_apm_callbacks_new();
    mongoc_apm_set_command_started_cb(callbacks, started);
    mongoc_apm_set_command_succeeded_cb(callbacks, succeeded);
    mongoc_apm_set_command_failed_cb(callbacks, failed);
    bool ok = client && (!set_version || mongoc_client_set_error_api(client, MONGOC_ERROR_API_VERSION_2)) &&
              mongoc_client_set_apm_callbacks(client, callbacks, monitor);
    mongoc_apm_callbacks_destroy(callbacks);
    return ok;
}

mongoc_uri_t *account_uri(const char *base, const bson_t *req) {
    bson_error_t error = {0};
    if (bson_has_field(req, "encodedLogin")) {
        /* The fixture sends escaped userinfo over stdin, never the command line. */
        const char prefix[] = "mongodb://127.0.0.1:";
        if (strncmp(base, prefix, sizeof(prefix) - 1) || strchr(base, '@')) return NULL;
        const char *mechanism = bson_has_field(req, "authMechanism") ? text(req, "authMechanism") : NULL;
        char *value = bson_strdup_printf("mongodb://%s:%s@%s&authSource=admin%s%s",
                                         text(req, "username"), text(req, "password"),
                                         base + strlen("mongodb://"), mechanism ? "&authMechanism=" : "",
                                         mechanism ? mechanism : "");
        mongoc_uri_t *parsed = mongoc_uri_new_with_error(value, &error);
        bson_free(value);
        if (parsed && mongoc_uri_get_tls(parsed)) return parsed;
        mongoc_uri_destroy(parsed);
        return NULL;
    }
    mongoc_uri_t *uri = mongoc_uri_new_with_error(base, &error);
    if (!uri) {
        return NULL;
    }
    const bool x509 = bson_has_field(req, "authMechanism") &&
                      !strcmp(text(req, "authMechanism"), "MONGODB-X509");
    const bool username = bson_has_field(req, "username");
    if (mongoc_uri_get_tls(uri) && (x509 || username) &&
        (!username || mongoc_uri_set_username(uri, text(req, "username"))) &&
        mongoc_uri_set_auth_source(uri, text(req, "authSource")) &&
        (x509 ? !bson_has_field(req, "password") : mongoc_uri_set_password(uri, text(req, "password"))) &&
        (!bson_has_field(req, "authMechanism") ||
         mongoc_uri_set_auth_mechanism(uri, text(req, "authMechanism")))) {
        return uri;
    }
    mongoc_uri_destroy(uri);
    return NULL;
}

static mongoc_client_t *new_account_client(const char *base, const bson_t *req) {
    bson_error_t error = {0};
    mongoc_uri_t *uri = account_uri(base, req);
    if (!uri) return NULL;
    mongoc_client_t *next = mongoc_client_new_from_uri_with_error(uri, &error);
    mongoc_uri_destroy(uri);
    return next;
}

/* These two fixed names exist only in the fixture's private directory.
 * Both setters must copy the strings before returning to this caller. */
void private_certificate(mongoc_client_t *client, mongoc_client_pool_t *pool) {
    if (!!client == !!pool) exit(2);
    mongoc_ssl_opt_t opt = *mongoc_ssl_opt_get_default();
    if (opt.weak_cert_validation || opt.allow_invalid_hostname) exit(2);
    char *ca = bson_strdup("ca.pem");
    char *leaf = bson_strdup("client.pem");
    opt.ca_file = ca;
    opt.pem_file = leaf;
    if (client) mongoc_client_set_ssl_opts(client, &opt);
    else mongoc_client_pool_set_ssl_opts(pool, &opt);
    bson_free(ca);
    bson_free(leaf);
}

/* slot 0 runs ordinary histories. Two additional authenticated owners
 * can keep cursors alive while a different client issues a command. */
typedef struct {
    mongoc_client_t *client;
    const mongoc_uri_t *borrowed;
    mongoc_uri_t *copy;
    description_state_t descriptions;
    settings_slot_t settings[2];
    mongoc_client_session_t *session;
    mongoc_client_session_t *alternate;
    uint8_t observed_sessions[3][16];
    unsigned session_ids;
    uint32_t fault_server;
    bool saved_time;
    bool have_topology;
    bson_oid_t topology_process;
    int64_t topology_counter;
    uint32_t saved_seconds, saved_increment;
    mongoc_change_stream_t *stream;
    cursor_pair_t cursors;
    bulk_handles_t bulk;
    mongoc_bulk_operation_t *collection_bulk;
    grid_state_t grid;
} actor_t;

static void compare_session_id(actor_t *actor, bson_t *result) {
    bson_iter_t outer, id;
    bson_subtype_t subtype;
    uint32_t length;
    const uint8_t *bytes;
    if (actor->session_ids > 3 || !bson_iter_init_find(&outer, result, "lsid") ||
        !bson_iter_recurse(&outer, &id) || !bson_iter_find(&id, "id") || !BSON_ITER_HOLDS_BINARY(&id)) exit(2);
    bson_iter_binary(&id, &subtype, &length, &bytes);
    if (subtype != BSON_SUBTYPE_UUID || length != 16) exit(2);
    bson_t matches = BSON_INITIALIZER;
    for (unsigned i = 0; i < actor->session_ids; ++i) {
        char key[] = {(char) ('A' + i), 0};
        BSON_APPEND_BOOL(&matches, key, memcmp(bytes, actor->observed_sessions[i], 16) == 0);
    }
    if (actor->session_ids < 3) memcpy(actor->observed_sessions[actor->session_ids], bytes, 16);
    ++actor->session_ids;
    BSON_APPEND_DOCUMENT(result, "matches", &matches);
    bson_destroy(&matches);
}

/* The adapter is a fresh single-threaded process. Only the child resets its
 * inherited client. It never issues an application operation after the fork. */
static void fork_session(actor_t *actor, monitor_t *monitor, const bson_t *req, bson_t *result) {
    const char *mode = text(req, "forkSession");
    bool checked = !strcmp(mode, "checked");
    if (bson_count_keys(req) != 2 || (!checked && strcmp(mode, "returned")) ||
        checked != (actor->session != NULL) || actor->session_ids != 1 || !monitor->events) exit(2);
    int pipefd[2];
    if (pipe(pipefd) < 0) exit(2);
    pid_t child = fork();
    if (child < 0) exit(2);
    if (child == 0) {
        close(pipefd[0]);
        mongoc_client_reset(actor->client);
        bool held = actor->session != NULL;
        if (held) mongoc_client_session_destroy(actor->session);
        bson_error_t error = {0};
        mongoc_client_session_t *next = mongoc_client_start_session(actor->client, NULL, &error);
        if (!next) _exit(2);
        bson_t out = BSON_INITIALIZER;
        BSON_APPEND_BOOL(&out, "destroyedInherited", held);
        BSON_APPEND_DOCUMENT(&out, "lsid", mongoc_client_session_get_lsid(next));
        mongoc_client_session_destroy(next);
        mongoc_client_reset(actor->client);
        mongoc_client_destroy(actor->client);
        BSON_APPEND_INT32(&out, "commands", (int32_t)monitor->count);
        ssize_t written;
        do {
            written = write(pipefd[1], bson_get_data(&out), out.len);
        } while (written < 0 && errno == EINTR);
        bool ok = written == (ssize_t)out.len;
        bson_destroy(&out);
        close(pipefd[1]);
        _exit(ok ? 0 : 2);
    }
    close(pipefd[1]);
    bson_reader_t *reader = bson_reader_new_from_fd(pipefd[0], true);
    bool eof = false;
    const bson_t *out = bson_reader_read(reader, &eof);
    bool ok = out && BSON_APPEND_DOCUMENT(result, "child", out);
    if (ok && (bson_reader_read(reader, &eof) || !eof)) ok = false;
    bson_reader_destroy(reader);
    int status;
    pid_t reaped;
    do {
        reaped = waitpid(child, &status, 0);
    } while (reaped < 0 && errno == EINTR);
    if (!ok || reaped != child || !WIFEXITED(status) || WEXITSTATUS(status) != 0) exit(2);
}

static void targeted_control(actor_t *actor, const bson_t *req, bson_t *result) {
    bson_t command, reply;
    bson_iter_t mode;
    bson_error_t error = {0};
    subdoc(req, "command", &command);
    if (!bson_has_field(req, "failPointControl") || strcmp(text(req, "database"), "admin") ||
        strcmp(text(&command, "configureFailPoint"), "failCommand") ||
        !bson_iter_init_find(&mode, &command, "mode")) {
        exit(2);
    }
    const bool disable = BSON_ITER_HOLDS_UTF8(&mode) && !strcmp(bson_iter_utf8(&mode, NULL), "off");
    if (!disable) {
        if (!actor->session || actor->fault_server || !BSON_ITER_HOLDS_DOCUMENT(&mode)) exit(2);
        actor->fault_server = mongoc_client_session_get_server_id(actor->session);
    }
    /* The interrupted statement can unpin the session. Keep its original server for cleanup. */
    if (!actor->fault_server) exit(2);
    mongoc_read_prefs_t *primary = mongoc_read_prefs_new(MONGOC_READ_PRIMARY);
    bool success = mongoc_client_command_simple_with_server_id(
        actor->client, "admin", &command, primary, actor->fault_server, &reply, &error);
    mongoc_read_prefs_destroy(primary);
    BSON_APPEND_BOOL(result, "success", success);
    BSON_APPEND_INT64(result, "server", actor->fault_server);
    BSON_APPEND_DOCUMENT(result, "reply", &reply);
    bson_destroy(&reply);
    if (disable && success) actor->fault_server = 0;
}

/* The first application hello supplies this run's opaque version. Only
 * the two typed fields are carried to subsequent waits on this endpoint. */
static void socket_probe(actor_t *actor, const bson_t *req, bson_t *result) {
    const char *mode = text(req, "socketProbe");
    bool bind = !strcmp(mode, "bind");
    if ((!bind && strcmp(mode, "await")) || bind == actor->have_topology ||
        strcmp(text(req, "database"), "admin") ||
        strcmp(text(req, "api"), "mongoc_client_command_simple")) exit(2);
    bson_t view, cmd, reply;
    subdoc(req, "command", &view);
    bson_iter_t it;
    if (bson_count_keys(&view) != (bind ? 1u : 2u) ||
        !bson_iter_init_find(&it, &view, "hello") || !BSON_ITER_HOLDS_INT32(&it) ||
        bson_iter_int32(&it) != 1) exit(2);
    bson_copy_to(&view, &cmd);
    bson_destroy(&view);
    if (!bind) {
        if (!bson_iter_init_find(&it, &cmd, "maxAwaitTimeMS") || !BSON_ITER_HOLDS_INT64(&it) ||
            bson_iter_int64(&it) < 1 || bson_iter_int64(&it) > 1000) exit(2);
        bson_t version;
        BSON_APPEND_DOCUMENT_BEGIN(&cmd, "topologyVersion", &version);
        BSON_APPEND_OID(&version, "processId", &actor->topology_process);
        BSON_APPEND_INT64(&version, "counter", actor->topology_counter);
        bson_append_document_end(&cmd, &version);
    }
    bson_error_t error = {0};
    int64_t start = bson_get_monotonic_time();
    bool ok = mongoc_client_command_simple(actor->client, "admin", &cmd, NULL, &reply, &error);
    BSON_APPEND_INT64(result, "elapsedMS", (bson_get_monotonic_time() - start) / 1000);
    BSON_APPEND_BOOL(result, "success", ok);
    if (ok) {
        BSON_APPEND_DOCUMENT(result, "reply", &reply);
        if (bind) {
            bson_t version;
            subdoc(&reply, "topologyVersion", &version);
            if (!bson_iter_init_find(&it, &version, "processId") || !BSON_ITER_HOLDS_OID(&it)) exit(2);
            actor->topology_process = *bson_iter_oid(&it);
            if (!bson_iter_init_find(&it, &version, "counter") || !BSON_ITER_HOLDS_INT64(&it)) exit(2);
            actor->topology_counter = bson_iter_int64(&it);
            actor->have_topology = true;
            bson_destroy(&version);
        }
    } else {
        bson_t issue;
        BSON_APPEND_DOCUMENT_BEGIN(result, "error", &issue);
        BSON_APPEND_BOOL(&issue, "streamSocket",
                         error.domain == MONGOC_ERROR_STREAM && error.code == MONGOC_ERROR_STREAM_SOCKET);
        BSON_APPEND_UTF8(&issue, "message", error.message);
        bson_append_document_end(result, &issue);
    }
    bson_destroy(&reply);
    bson_destroy(&cmd);
}

static void invoke_selected(actor_t *actor, const bson_t *req, bson_t *result) {
    if (bson_has_field(req, "socketProbe")) {
        socket_probe(actor, req, result);
        return;
    }
    if (!strcmp(text(req, "api"), "mongoc_client_set_sockettimeoutms")) {
        bson_iter_t it;
        if (!actor->have_topology || !bson_iter_init_find(&it, req, "socketMS") ||
            !BSON_ITER_HOLDS_INT32(&it) || bson_iter_int32(&it) < 1 || bson_iter_int32(&it) > 5000) exit(2);
        mongoc_client_set_sockettimeoutms(actor->client, bson_iter_int32(&it));
        BSON_APPEND_BOOL(result, "success", true);
        return;
    }
    if (!strcmp(text(req, "api"), "mongoc_client_command_simple_with_server_id") &&
        bson_has_field(req, "failPointControl")) {
        targeted_control(actor, req, result);
        return;
    }
    bool other = bson_has_field(req, "alternateSession");
    mongoc_client_session_t **session = other ? &actor->alternate : &actor->session;
    bool last_session = bson_has_field(req, "poolOrder") && actor->alternate &&
                        !strcmp(text(req, "api"), "mongoc_client_session_destroy");
    if (bson_has_field(req, "snapshotTime") || (other && !actor->session && !last_session)) exit(2);
    if (bson_has_field(req, "reuseSnapshotTime")) {
        if (!other || !actor->saved_time || strcmp(text(req, "api"), "mongoc_client_start_session")) exit(2);
        bson_t bound;
        bson_copy_to(req, &bound);
        BSON_APPEND_TIMESTAMP(&bound, "snapshotTime", actor->saved_seconds, actor->saved_increment);
        invoke(actor->client, session, actor->settings, &bound, result);
        bson_destroy(&bound);
        actor->saved_time = false;
    } else {
        invoke(actor->client, session, actor->settings, req, result);
        if ((bson_has_field(req, "poolOrder") || bson_has_field(req, "forkIdentity")) &&
            !strcmp(text(req, "api"), "mongoc_client_session_get_lsid"))
            compare_session_id(actor, result);
    }
    if (bson_has_field(req, "saveSnapshotTime")) {
        bson_iter_t stamp;
        if (other || actor->saved_time || strcmp(text(req, "api"), "mongoc_client_session_get_snapshot_time") ||
            !bson_iter_init_find(&stamp, result, "time") || !BSON_ITER_HOLDS_TIMESTAMP(&stamp)) exit(2);
        bson_iter_timestamp(&stamp, &actor->saved_seconds, &actor->saved_increment);
        actor->saved_time = true;
    }
}

void pool_statement(mongoc_client_t *client, const bson_t *request, bson_t *result) {
    const char *api = text(request, "api");
    if (strcmp(api, "mongoc_collection_find_with_opts") && strcmp(api, "mongoc_collection_insert_one")) exit(2);
    actor_t actor = {.client = client};
    invoke_selected(&actor, request, result);
}

/* Only the existing private client's URI can be copied. Settings may
 * change compressors, database and policy, never endpoints or credentials. */
static bool uri_operation(actor_t *actor, const bson_t *req, bson_t *result, monitor_t *monitor) {
    const char *api = text(req, "api");
    bool success = false;
    if (!strcmp(api, "mongoc_client_get_uri")) {
        actor->borrowed = mongoc_client_get_uri(actor->client);
        success = actor->borrowed != NULL;
    } else if (!strcmp(api, "mongoc_uri_copy")) {
        if (actor->borrowed && !actor->copy) {
            actor->copy = mongoc_uri_copy(actor->borrowed);
            success = actor->copy != NULL;
        }
    } else if (!strcmp(api, "mongoc_uri_set_compressors")) {
        bson_iter_t it;
        if (actor->copy && bson_iter_init_find(&it, req, "compressors")) {
            const char *value = BSON_ITER_HOLDS_NULL(&it) ? NULL : text(req, "compressors");
            warned = false;
            success = mongoc_uri_set_compressors(actor->copy, value);
            BSON_APPEND_BOOL(result, "warned", warned);
        }
    } else if (!strcmp(api, "mongoc_uri_get_compressors")) {
        const mongoc_uri_t *uri = !strcmp(text(req, "source"), "copy") ? actor->copy : actor->borrowed;
        bson_iter_t it;
        if (uri && bson_iter_init(&it, mongoc_uri_get_compressors(uri))) {
            bson_array_builder_t *names;
            BSON_APPEND_ARRAY_BUILDER_BEGIN(result, "names", &names);
            while (bson_iter_next(&it)) {
                bson_array_builder_append_utf8(names, bson_iter_key(&it), -1);
            }
            bson_append_array_builder_end(result, names);
            success = true;
        }
    } else if (!strcmp(api, "mongoc_client_new_from_uri")) {
        if (actor->copy && !actor->session && !actor->alternate && !actor->stream && !actor->cursors.original &&
            !actor->cursors.copy && !actor->grid.bucket && !actor->grid.legacy &&
            !bulk_handles_open(&actor->bulk) && !actor->collection_bulk &&
            !owns_namespaces(actor->settings)) {
            mongoc_client_t *next = mongoc_client_new_from_uri(actor->copy);
            if (next && monitor_client(next, monitor, true)) {
                actor->borrowed = NULL;
                monitor->events = NULL;
                mongoc_client_destroy(actor->client);
                actor->client = next;
                success = true;
            } else {
                mongoc_client_destroy(next);
            }
        }
    } else {
        return false;
    }
    BSON_APPEND_BOOL(result, "success", success);
    return true;
}

/* Check out all the handles before returning any. A never-used handle may
 * be discarded on return, so execute one explicit ping per live session.
 * Retain public getter results and leave monitoring enabled throughout. */
static void reserve_sessions(mongoc_client_t *client, const bson_t *req, bson_t *result) {
    bson_iter_t it;
    if (bson_count_keys(req) != 2 || !bson_iter_init_find(&it, req, "retireSessions") ||
        !BSON_ITER_HOLDS_INT32(&it)) exit(2);
    int32_t count = bson_iter_int32(&it);
    if (count != 2 && count != 10000 && count != 10001) exit(2);
    mongoc_client_session_t **held = bson_malloc0((size_t)count * sizeof(*held));
    bson_t ping = BSON_INITIALIZER;
    BSON_APPEND_INT32(&ping, "ping", 1);
    bson_array_builder_t *ids;
    if (!BSON_APPEND_ARRAY_BUILDER_BEGIN(result, "ids", &ids)) exit(2);
    bson_error_t error = {0};
    bool ok = true;
    int32_t opened = 0;
    while (opened < count && ok) {
        mongoc_client_session_t *session = mongoc_client_start_session(client, NULL, &error);
        if (!session) {
            ok = false;
            break;
        }
        if (!bson_array_builder_append_document(ids, mongoc_client_session_get_lsid(session))) exit(2);
        held[opened++] = session;
        bson_t opts = BSON_INITIALIZER;
        ok = mongoc_client_session_append(session, &opts, &error) &&
             mongoc_client_command_with_opts(client, "admin", &ping, NULL, &opts, NULL, &error);
        bson_destroy(&opts);
    }
    if (!bson_append_array_builder_end(result, ids)) exit(2);
    for (int32_t i = 0; i < opened; ++i) mongoc_client_session_destroy(held[i]);
    bson_free(held);
    bson_destroy(&ping);
    BSON_APPEND_BOOL(result, "success", ok);
    if (!ok) BSON_APPEND_INT32(result, "error", error.code);
}

int main(int argc, char **argv) {
#ifdef MONGODB_ENCRYPTION_ADAPTER
    if (argc > 0 && !strcmp(argv[0], "mongocryptd")) return observed_child(argc, argv);
#endif
    bool x509_pool = argc == 3 && !strcmp(argv[2], "--x509-pool");
    bool x509_client = argc == 3 && !strcmp(argv[2], "--x509-client");
    bool pooled = x509_pool || (argc == 3 && !strcmp(argv[2], "--pool"));
    bool error_api = argc == 3 && !strcmp(argv[2], "--error-api");
    if (argc != 2 && !pooled && !error_api && !x509_client) {
        return 2;
    }
    if (argc == 2 && !strcmp(argv[1], "--bson-corpus")) {
        return driver_bson_corpus_main();
    }
    if (argc == 2 && !strcmp(argv[1], "--bson-prose")) {
        return driver_bson_prose_main();
    }
    if (argc == 2 && !strcmp(argv[1], "--bson-vectors")) {
        return driver_bson_vectors_main();
    }
    if (argc == 2 && !strcmp(argv[1], "--bson-time")) {
        return driver_bson_time_main();
    }
    if (argc == 2 && (!strcmp(argv[1], "--driver-runtime") || !strcmp(argv[1], "--log-settings") ||
                      !strcmp(argv[1], "--library"))) {
        return driver_runtime_main(argv[1]);
    }
    if (MONGOC_TRACE_ENABLED && argc == 2 &&
        (!strcmp(argv[1], "--uri-disclosure") || !strcmp(argv[1], "--dns-txt"))) {
        /* Startup may trace before the URI handler is installed. Keep
         * those lines separate from the strict BSON transport. */
        int output = dup(STDOUT_FILENO);
        if (output < 0 || dup2(STDERR_FILENO, STDOUT_FILENO) < 0) return 2;
        mongoc_init();
        if (fflush(stdout) || dup2(output, STDOUT_FILENO) < 0 || close(output)) return 2;
    } else {
        mongoc_init();
    }
    if (argc == 2 && (!strcmp(argv[1], "--socket-pair") || !strcmp(argv[1], "--tls-pair"))) {
        /* Reserve stdout for BSON. The TLS fixture captures server name
         * indications only during the corresponding handshake. */
        mongoc_log_set_handler(NULL, NULL);
        int status = driver_socket_main(!strcmp(argv[1], "--tls-pair"));
        mongoc_cleanup();
        return status;
    }
    if (argc == 2 && (!strcmp(argv[1], "--parse-uri") || !strcmp(argv[1], "--uri-prose") ||
                      !strcmp(argv[1], "--dns-srv") ||
                      !strcmp(argv[1], "--uri-disclosure") || !strcmp(argv[1], "--dns-txt"))) {
        int status = driver_uri_main(argv[1]);
        mongoc_cleanup();
        return status;
    }
    mongoc_log_set_handler(driver_log, NULL);
    actor_t actors[3] = {0};
    pool_observer_t *pool = pooled ? pool_begin(x509_pool) : NULL;
    if (!pooled) actors[0].client = mongoc_client_new(argv[1]);
    const int32_t initial_uri_warnings = unsupported_uri_options;
    monitor_t monitor = {0};
    command_probe_t probe = {0};
    command_log_t logs = {0};
    if (!pooled && !monitor_client(actors[0].client, &monitor, !error_api)) {
        return 2;
    }
    bson_reader_t *reader = bson_reader_new_from_fd(STDIN_FILENO, false);
    bool eof;
    bool closed = false;
    bson_t *label_reply = NULL;
    const bson_t *req;
    while ((req = bson_reader_read(reader, &eof))) {
        if (closed) return 2;
        bson_iter_t it;
        actor_t *actor = actors;
        if (bson_iter_init_find(&it, req, "clientSlot")) {
            if (!BSON_ITER_HOLDS_INT32(&it) || bson_iter_int32(&it) < 1 || bson_iter_int32(&it) > 2) {
                return 2;
            }
            actor = &actors[bson_iter_int32(&it)];
        }
        bson_t result = BSON_INITIALIZER, events = BSON_INITIALIZER;
        if (bson_has_field(req, "refreshFixture")) {
            /* A dedicated loopback process, after both clients were constructed. */
            const char *current = getenv("AWS_ACCESS_KEY_ID");
            const char *mode = text(req, "refreshFixture");
            if (pooled || actor != actors + 1 || !actor->client || !current ||
                strcmp(current, "fixtureEnvironment") || !bson_has_field(req, "authCheck") ||
                strcmp(text(req, "api"), "mongoc_collection_find_with_opts") ||
                setenv("AWS_ACCESS_KEY_ID", "fixtureReplacement", 1)) return 2;
            if (!strcmp(mode, "add")) {
                if (setenv("AWS_SESSION_TOKEN", "contractTemporaryFixture", 1)) return 2;
            } else if (!strcmp(mode, "remove")) {
                if (unsetenv("AWS_SESSION_TOKEN")) return 2;
            } else return 2;
        }
        if (bson_has_field(req, "apiUriOptions")) {
            BSON_APPEND_INT32(&result, "unsupportedUriOptions", initial_uri_warnings);
        }
        if (bson_has_field(req, "compressorOffer")) {
            BSON_APPEND_BOOL(&result, "unsupportedCompressor", unsupported_compressor);
        }
        bson_t metadata = BSON_INITIALIZER;
        bson_t checkout = BSON_INITIALIZER;
        monitor.checkout_failures = bson_has_field(req, "observeCheckout") ? &checkout : NULL;
        monitor.checkout_count = 0;
        monitor.cursor = bson_has_field(req, "observeStream") || bson_has_field(req, "observeResume") ||
                         bson_has_field(req, "observeCursor") ||
                         bson_has_field(req, "observeAttemptCursor");
        monitor.write_result = bson_has_field(req, "observeWriteResult");
        monitor.server_replies = bson_has_field(req, "observeServerReplies");
        monitor.decryption_events = bson_has_field(req, "observeDecryptionEvents");
        monitor.snapshot = bson_has_field(req, "observeSnapshot");
        bool oidc = bson_has_field(req, "oidcCheck");
        bson_t callbacks = BSON_INITIALIZER;
        if (oidc) {
            if (pooled || actor != actors || !oidc_closed()) return 2;
            oidc_collect(&callbacks, req);
        }
        monitor.attempts = oidc || bson_has_field(req, "observeAttempts");
        monitor.attempt_errors = oidc || bson_has_field(req, "observeAttemptErrors");
        monitor.attempt_ports = bson_has_field(req, "observeAttemptPorts");
        monitor.attempt_members = bson_has_field(req, "observeAttemptMembers");
        if (bson_has_field(req, "afterAttempt")) {
            if (pooled || actor != actors || !monitor.attempts || !actors[1].client || monitor.retry_control) return 2;
            const mongoc_uri_t *uri = mongoc_client_get_uri(actors[1].client);
            const mongoc_host_list_t *host = mongoc_uri_get_hosts(uri);
            if (!host || host->next || strcmp(host->host, "127.0.0.1")) return 2;
            monitor.retry_control = mongoc_client_new_from_uri(uri);
            if (!monitor.retry_control) return 2;
            monitor.after_attempt = req;
        }
        monitor.router = bson_has_field(req, "observeRouter");
        monitor.selected = bson_has_field(req, "observeSelected");
        monitor.watch_target = bson_has_field(req, "observeWatchTarget") || bson_has_field(req, "observeCursorTarget") ||
                               bson_has_field(req, "observeTxnHost") || bson_has_field(req, "observeCatalogMember") ||
                               bson_has_field(req, "observeSecondarySeed");
        monitor.cursor_service = bson_has_field(req, "observeCursorService");
        monitor.operation = bson_has_field(req, "observeOperation");
        monitor.metadata = monitor.cursor || monitor.write_result || monitor.snapshot || monitor.attempts ||
                           monitor.server_replies || monitor.decryption_events ||
                           monitor.router || bson_has_field(req, "observeTimes")
                               ? &metadata : NULL;
        monitor.metadata_count = 0;
        /* Unified runner controls are outside the application's event list. */
        monitor.events = bson_has_field(req, "failPointControl") ? NULL : &events;
        monitor.count = 0;
        bson_t messages = BSON_INITIALIZER;
        bson_t discovery = BSON_INITIALIZER;
        mongoc_host_list_t seed;
        if (bson_has_field(req, "observeDiscovery")) {
            if (!bson_has_field(req, "observeApm")) return 2;
            probe.discovery = &discovery;
            probe.discovery_count = 0;
        }
        if (bson_has_field(req, "observeLogs")) {
            if (!logs.installed || actor != actors) return 2;
            logs.messages = &messages;
            logs.count = 0;
        }
        if (bson_has_field(req, "observeApm")) {
            if (monitor.metadata || actor != actors || !actor->client) {
                return 2;
            }
            probe.started = &events;
            probe.events = &metadata;
            probe.starts = probe.count = 0;
            /* The last callback may run during destruction of the client. */
            const mongoc_host_list_t *host = mongoc_uri_get_hosts(mongoc_client_get_uri(actor->client));
            if (!host) return 2;
            seed = *host;
            seed.next = NULL;
            probe.host = &seed;
        }
        const bool pool_actor = pooled && actor == actors;
        if (pooled && !pool_actor && (actor != actors + 1 ||
            (!bson_has_field(req, "defaultClient") && !bson_has_field(req, "failPointControl") &&
             !bson_has_field(req, "controlFixture")))) return 2;
        const bool inspect_label = !strcmp(text(req, "api"), "mongoc_error_has_label");
        if (!inspect_label && label_reply) {
            bson_destroy(label_reply);
            label_reply = NULL;
        }
        if (inspect_label) {
            if (pooled || actor != actors || !label_reply || bson_count_keys(req) != 2) return 2;
            BSON_APPEND_BOOL(&result, "value", mongoc_error_has_label(label_reply, text(req, "label")));
        } else if (!strcmp(text(req, "api"), "mongoc_client_set_ssl_opts")) {
            if (!x509_client || actor != actors || !actor->client) return 2;
            private_certificate(actor->client, NULL);
            x509_client = false;
            BSON_APPEND_BOOL(&result, "success", true);
        } else if (!strcmp(text(req, "api"), "mongoc_client_set_error_api")) {
            if (!error_api || actor != actors || !actor->client || bson_count_keys(req) != 2 ||
                !bson_iter_init_find(&it, req, "version") || !BSON_ITER_HOLDS_INT32(&it)) return 2;
            logged_error = false;
            bool ok = mongoc_client_set_error_api(actor->client, bson_iter_int32(&it));
            BSON_APPEND_BOOL(&result, "success", ok);
            BSON_APPEND_BOOL(&result, "loggedError", logged_error);
        } else if (pool_actor && pool_control(pool, argv[1], &actor->client, req, &result)) {
            /* Pool lifecycle and publication of the initial discovery events. */
        } else if (bson_has_field(req, "retireSessions")) {
            if (pooled || actor != actors || !actor->client || actor->session ||
                strcmp(text(req, "api"), "mongoc_client_start_session")) return 2;
            reserve_sessions(actor->client, req, &result);
        } else if (!strcmp(text(req, "api"), "mongoc_client_destroy") ||
                   !strcmp(text(req, "api"), "mongoc_client_reset")) {
            if (pooled || actor != actors || !actor->client || actor->alternate || actor->stream ||
                actor->cursors.original || actor->cursors.copy || actor->grid.bucket || actor->grid.legacy ||
                bulk_handles_open(&actor->bulk) || actor->collection_bulk || owns_namespaces(actor->settings)) {
                return 2;
            }
            if (!strcmp(text(req, "api"), "mongoc_client_reset")) {
                if (bson_has_field(req, "forkSession")) fork_session(actor, &monitor, req, &result);
                else mongoc_client_reset(actor->client);
            } else {
                if (actor->session) return 2;
                /* Leave the command callbacks installed through endSessions. */
                mongoc_client_destroy(actor->client);
                actor->client = NULL;
                closed = true;
            }
            BSON_APPEND_BOOL(&result, "success", true);
        } else if (!strcmp(text(req, "api"), "mongoc_client_new") && bson_has_field(req, "routerController")) {
            if (pooled || actor == actors || actor->client || !actors[0].client || bson_count_keys(req) != 3) return 2;
            const mongoc_host_list_t *host = mongoc_uri_get_hosts(mongoc_client_get_uri(actors[0].client));
            if (actor == actors + 2 && host) host = host->next;
            if (!host || strcmp(host->host, "127.0.0.1") || !host->port) return 2;
            char *uri = bson_strdup_printf("mongodb://%s/?directConnection=false", host->host_and_port);
            actor->client = mongoc_client_new(uri);
            bson_free(uri);
            if (!monitor_client(actor->client, &monitor, true)) return 2;
            BSON_APPEND_INT32(&result, "port", host->port);
            BSON_APPEND_BOOL(&result, "success", true);
        } else if (!strcmp(text(req, "api"), "mongoc_client_new")) {
            const bool defaults = bson_has_field(req, "defaultClient");
            if (actor != actors + 1 || actor->client || bson_count_keys(req) != (defaults ? 3u : 2u)) {
                return 2;
            }
            if (defaults) {
                /* Do not copy the application's disabled retries to another named entity. */
                /* The discovery pool has not checked out a client yet. Its test
                 * controller uses the same seed, without the application name. */
                mongoc_uri_t *seed = pooled ? mongoc_uri_new(argv[1]) : NULL;
                if (pooled && !seed) return 2;
                const mongoc_uri_t *source = pooled ? seed : mongoc_client_get_uri(actors[0].client);
                const mongoc_host_list_t *host = mongoc_uri_get_hosts(source);
                if (!host || host->next || strcmp(host->host, "127.0.0.1")) return 2;
                char *uri = bson_strdup_printf("mongodb://%s/?directConnection=true", host->host_and_port);
                if (seed) mongoc_uri_destroy(seed);
                actor->client = mongoc_client_new(uri);
                bson_free(uri);
            } else {
                actor->client = mongoc_client_new(argv[1]);
            }
            if (!monitor_client(actor->client, &monitor, true)) return 2;
            BSON_APPEND_BOOL(&result, "success", true);
        } else if (bson_has_field(req, "identitySnapshots")) {
            if (pooled || actor != actors || actor->session ||
                strcmp(text(req, "api"), "mongoc_client_new_from_uri_with_error")) return 2;
            observe_identities(argv[1], req, &result);
        } else if (!strcmp(text(req, "api"), "mongoc_client_new_from_uri_with_error")) {
            if (actor->session || actor->alternate || actor->stream || actor->cursors.original || actor->cursors.copy ||
                actor->grid.bucket || actor->grid.legacy || bulk_handles_open(&actor->bulk) || actor->collection_bulk ||
                owns_namespaces(actor->settings)) {
                return 2;
            }
            mongoc_client_t *next = new_account_client(argv[1], req);
            if (!monitor_client(next, &monitor, true)) {
                mongoc_client_destroy(next);
                return 2;
            }
            monitor.events = NULL;
            if (actor->client) {
                mongoc_client_destroy(actor->client);
            }
            actor->client = next;
            BSON_APPEND_BOOL(&result, "success", true);
        } else if (!actor->client) {
            return 2;
        } else if (bson_has_field(req, "oidcCallback")) {
            if (pooled || actor != actors || actor->session || oidc) return 2;
            logged_error = false;
            invoke_oidc(actor->client, req, &result);
            BSON_APPEND_BOOL(&result, "loggedError", logged_error);
#ifdef MONGODB_ENCRYPTION_ADAPTER
        } else if (bson_has_field(req, "kmipStream")) {
            if (actor != actors || pooled || actor->session || !vault_closed()) return 2;
            kmip_stream(actor->client, req, &result);
        } else if (bson_has_field(req, "kmsTLS") || bson_has_field(req, "kmsSetup")) {
            if (actor != actors || pooled || actor->session || !vault_closed()) return 2;
            kms_tls_constructor(actor->client, req, &result);
        } else if (bson_has_field(req, "automaticBatch")) {
            if (actor != actors || pooled || actor->session || !vault_closed()) return 2;
            warned = false;
            automatic_batch(actor->client, req, &result);
            BSON_APPEND_BOOL(&result, "warned", warned);
        } else if (bson_has_field(req, "vault") || bson_has_field(req, "queryable")) {
            if (pooled || actor->session || (actor != actors && (actor != actors + 1 ||
                !bson_has_field(req, "vault") || bson_has_field(req, "queryable")))) return 2;
            invoke_vault(actor->client, actors[1].client, &monitor, req, &result);
#endif
        } else if (bson_has_field(req, "genericProbe")) {
            if (pooled || actor != actors || actor->session ||
                strcmp(text(req, "api"), "mongoc_database_command_with_opts")) return 2;
            invoke_generic(actor->client, req, &result);
        } else if (bson_has_field(req, "inspectNamespace")) {
            inspect_namespace(actor->client, req, &result);
        } else if (bson_has_field(req, "bulkHandle")) {
            invoke_bulk_handle(actor->client, actor->session, actor->descriptions.id, &actor->bulk, req, &result);
        } else if (!invoke_apm(actor->client, &probe, req, &result) &&
                   !invoke_logging(actor->client, &logs, req, &result) &&
                   !uri_operation(actor, req, &result, &monitor) &&
                   !invoke_owner(actor->client, &actor->copy, actor->settings, req, &result) &&
                   !invoke_settings(actor->client, actor->settings, req, &result) &&
                   !invoke_description(actor->client, &actor->descriptions, req, &result) &&
                   !invoke_collection_bulk(actor->client, actor->session, actor->descriptions.id,
                                           &actor->collection_bulk, req, &result) &&
                   !invoke_grid(actor->client, &actor->grid, req, &result) &&
                   !invoke_stream(actor->client, &actor->stream, req, &result) &&
                   !invoke_cursor(actor->client, &actor->cursors, actor->descriptions.id, req, &result)) {
            invoke_selected(actor, req, &result);
        }
        /* Keep a copy of the interrupted operation's BSON for adjacent label lookups. */
        if (bson_has_field(req, "retainTransactionError")) {
            const char *op = text(req, "retainTransactionError");
            if (pooled || actor != actors || label_reply || (strcmp(op, "find") && strcmp(op, "insert"))) return 2;
            bson_t error;
            subdoc(&result, !strcmp(op, "find") ? "errorReply" : "reply", &error);
            label_reply = bson_copy(&error);
            bson_destroy(&error);
        }
        monitor.events = NULL;
        if (pool_actor || (pooled && bson_has_field(req, "observeIntervalMS"))) {
            pool_collect(pool, req, &events, &result);
        }
        if (logs.messages) {
            BSON_APPEND_ARRAY(&result, "logs", &messages);
            logs.messages = NULL;
        }
        bson_destroy(&messages);
        if (probe.discovery) {
            BSON_APPEND_ARRAY(&result, "discovery", &discovery);
            probe.discovery = NULL;
        }
        bson_destroy(&discovery);
        if (probe.events) {
            BSON_APPEND_ARRAY(&result, "callbacks", probe.events);
            probe.started = probe.events = NULL;
            probe.host = NULL;
        }
        if (oidc) {
            oidc_collect(NULL, NULL);
            BSON_APPEND_ARRAY(&result, "oidcCallbacks", &callbacks);
        }
        bson_destroy(&callbacks);
        if (monitor.metadata) {
            const char *key = oidc ? "oidcAttempts" : monitor.router ? "routerEvents" : monitor.attempts ? "attemptEvents" :
                              monitor.decryption_events ? "aggregateCompletions" :
                              monitor.server_replies ? "serverReplies" :
                              monitor.cursor ? "batches" : monitor.write_result ? "succeeded" :
                              monitor.snapshot ? "snapshotReplies" : "clocks";
            BSON_APPEND_ARRAY(&result, key, &metadata);
            monitor.metadata = NULL;
        }
        if (monitor.retry_control) {
            monitor.after_attempt = NULL;
            mongoc_client_destroy(monitor.retry_control);
            monitor.retry_control = NULL;
        }
        bson_destroy(&metadata);
        if (monitor.checkout_failures) {
            BSON_APPEND_ARRAY(&result, "checkoutFailures", &checkout);
            monitor.checkout_failures = NULL;
        }
        bson_destroy(&checkout);
#ifdef MONGODB_ENCRYPTION_ADAPTER
        vault_observe(req, &result);
#endif
        if (bson_has_field(req, "iterateWatch")) {
            bson_t empty = BSON_INITIALIZER;
            BSON_APPEND_ARRAY(&result, "continuations", &events);
            BSON_APPEND_ARRAY(&result, "events", &empty);
            bson_destroy(&empty);
        } else {
            BSON_APPEND_ARRAY(&result, "events", &events);
        }
        if (fwrite(bson_get_data(&result), 1, result.len, stdout) != result.len || fflush(stdout)) {
            return 2;
        }
        bson_destroy(&events);
        bson_destroy(&result);
    }
    bson_reader_destroy(reader);
    if (!oidc_closed()) return 2;
#ifdef MONGODB_ENCRYPTION_ADAPTER
    if (!vault_closed()) return 2;
#endif
    bson_destroy(label_reply);
    if (pooled) pool_finish(pool);
    if (logs.options) {
        mongoc_structured_log_opts_destroy(logs.options);
        return 2;
    }
    if (probe.table) {
        mongoc_apm_callbacks_destroy(probe.table);
        return 2;
    }
    for (size_t i = 0; i < sizeof actors / sizeof *actors; i++) {
        actor_t *actor = &actors[i];
        mongoc_uri_destroy(actor->copy);
        if (bulk_handles_open(&actor->bulk) || actor->collection_bulk) {
            return 2;
        }
        destroy_descriptions(&actor->descriptions);
        destroy_settings(actor->settings);
        if (actor->client) {
            destroy_grid(&actor->grid);
            mongoc_cursor_destroy(actor->cursors.original);
            mongoc_cursor_destroy(actor->cursors.copy);
            mongoc_change_stream_destroy(actor->stream);
            mongoc_client_session_destroy(actor->alternate);
            mongoc_client_session_destroy(actor->session);
            mongoc_client_destroy(actor->client);
        }
    }
    mongoc_cleanup();
    return eof ? 0 : 2;
}
