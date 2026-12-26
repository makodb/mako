/* Keep an original and a clone per client across calls. Local getters do not
 * trigger iteration. The command monitor records any network activity. */
#include "driver.h"
#include <stdlib.h>
#include <string.h>

static mongoc_read_prefs_t *cursor_preference(const bson_t *req) {
    if (!bson_has_field(req, "cursorPreference")) return NULL;
    const char *mode = text(req, "cursorPreference");
    if (!strcmp(mode, "primary")) return mongoc_read_prefs_new(MONGOC_READ_PRIMARY);
    if (!strcmp(mode, "primaryPreferred")) return mongoc_read_prefs_new(MONGOC_READ_PRIMARY_PREFERRED);
    if (!strcmp(mode, "secondary")) return mongoc_read_prefs_new(MONGOC_READ_SECONDARY);
    if (!strcmp(mode, "secondaryPreferred")) return mongoc_read_prefs_new(MONGOC_READ_SECONDARY_PREFERRED);
    if (!strcmp(mode, "nearest")) return mongoc_read_prefs_new(MONGOC_READ_NEAREST);
    exit(2);
}

bool invoke_cursor(mongoc_client_t *client, cursor_pair_t *pair, uint32_t selected,
                   const bson_t *req, bson_t *out) {
    const char *api = text(req, "api");
    mongoc_cursor_t **cursor = bson_has_field(req, "cursorCopy") ? &pair->copy : &pair->original;
    if (!strcmp(api, "mongoc_collection_find_with_opts") && bson_has_field(req, "keepCursor")) {
        if (*cursor) {
            exit(2);
        }
        bson_t opts, filter;
        subdoc(req, "opts", &opts);
        subdoc(req, "filter", &filter);
        const char *db = bson_has_field(req, "database") ? text(req, "database") : "contract";
        mongoc_collection_t *coll = mongoc_client_get_collection(client, db, text(req, "collection"));
        mongoc_read_prefs_t *preference = cursor_preference(req);
        *cursor = mongoc_collection_find_with_opts(coll, &filter, &opts, preference);
        mongoc_read_prefs_destroy(preference);
        BSON_APPEND_BOOL(out, "success", *cursor != NULL);
        mongoc_collection_destroy(coll);
        bson_destroy(&filter);
        bson_destroy(&opts);
    } else if (!strcmp(api, "mongoc_collection_aggregate") && bson_has_field(req, "keepCursor")) {
        if (*cursor) exit(2);
        bson_t opts, pipeline;
        subdoc(req, "opts", &opts);
        subdoc(req, "pipeline", &pipeline);
        mongoc_collection_t *coll = mongoc_client_get_collection(client, "contract", text(req, "collection"));
        *cursor = mongoc_collection_aggregate(coll, MONGOC_QUERY_NONE, &pipeline, &opts, NULL);
        BSON_APPEND_BOOL(out, "success", *cursor != NULL);
        mongoc_collection_destroy(coll);
        bson_destroy(&pipeline);
        bson_destroy(&opts);
    } else if (!strcmp(api, "mongoc_cursor_new_from_command_reply_with_opts")) {
        if (*cursor || !bson_has_field(req, "reply")) {
            exit(2);
        }
        bson_t reply, opts;
        subdoc(req, "reply", &reply);
        subdoc(req, "opts", &opts);
        /* The driver consumes the heap copy. The views belong to this request. */
        *cursor = mongoc_cursor_new_from_command_reply_with_opts(
            client, bson_copy(&reply), bson_has_field(req, "opts") ? &opts : NULL);
        BSON_APPEND_BOOL(out, "success", *cursor != NULL);
        bson_destroy(&opts);
        bson_destroy(&reply);
    } else if (!*cursor) {
        return false;
    } else if (!strcmp(api, "mongoc_cursor_clone")) {
        if (pair->copy) {
            exit(2);
        }
        pair->copy = mongoc_cursor_clone(*cursor);
        BSON_APPEND_BOOL(out, "success", pair->copy != NULL);
    } else if (!strcmp(api, "mongoc_cursor_set_server_id")) {
        const char *key = text(req, "server");
        if (strcmp(key, "zero") && (strcmp(key, "selected") || !selected)) {
            exit(2);
        }
        BSON_APPEND_BOOL(out, "accepted", mongoc_cursor_set_server_id(*cursor, !strcmp(key, "zero") ? 0 : selected));
    } else if (!strcmp(api, "mongoc_cursor_get_server_id")) {
        BSON_APPEND_INT64(out, "server", (int64_t) mongoc_cursor_get_server_id(*cursor));
    } else if (!strcmp(api, "mongoc_cursor_get_host")) {
        mongoc_host_list_t host = {0};
        mongoc_cursor_get_host(*cursor, &host);
        BSON_APPEND_UTF8(out, "host", host.host_and_port);
    } else if (!strcmp(api, "mongoc_cursor_next")) {
        if (bson_has_field(req, "drainRemaining")) {
            /* Leave cursor release to actor teardown after recording this call. */
            bson_error_t error = {0};
            bool ok = drain_rows(*cursor, out, &error);
            BSON_APPEND_BOOL(out, "success", ok);
            if (!ok) BSON_APPEND_UTF8(out, "message", error.message);
            return true;
        }
        const bson_t *row = NULL;
        bool advanced = mongoc_cursor_next(*cursor, &row);
        BSON_APPEND_BOOL(out, "advanced", advanced);
        if (row) {
            BSON_APPEND_DOCUMENT(out, "row", row);
        }
    } else if (!strcmp(api, "mongoc_cursor_more")) {
        BSON_APPEND_BOOL(out, "more", mongoc_cursor_more(*cursor));
    } else if (!strcmp(api, "mongoc_cursor_get_id")) {
        BSON_APPEND_INT64(out, "id", mongoc_cursor_get_id(*cursor));
    } else if (!strcmp(api, "mongoc_cursor_current")) {
        const bson_t *current = mongoc_cursor_current(*cursor);
        if (current) {
            BSON_APPEND_DOCUMENT(out, "row", current);
        } else {
            BSON_APPEND_NULL(out, "row");
        }
    } else if (!strcmp(api, "mongoc_cursor_error")) {
        bson_error_t error = {0};
        bool failed = mongoc_cursor_error(*cursor, &error);
        BSON_APPEND_BOOL(out, "failed", failed);
        if (failed) {
            BSON_APPEND_BOOL(out, "invalidCursor", error.domain == MONGOC_ERROR_CURSOR &&
                             error.code == MONGOC_ERROR_CURSOR_INVALID_CURSOR);
            BSON_APPEND_UTF8(out, "message", error.message);
        }
    } else if (!strcmp(api, "mongoc_cursor_error_document")) {
        const bson_t *reply = NULL;
        bson_error_t error = {0};
        bool failed = mongoc_cursor_error_document(*cursor, &error, &reply);
        BSON_APPEND_BOOL(out, "failed", failed);
        if (failed) {
            BSON_APPEND_UTF8(out, "message", error.message);
        }
        if (reply) {
            BSON_APPEND_DOCUMENT(out, "reply", reply);
        }
    } else if (!strcmp(api, "mongoc_cursor_set_limit")) {
        bson_iter_t it;
        if (!bson_iter_init_find(&it, req, "limit") || !BSON_ITER_HOLDS_INT64(&it) ||
            bson_iter_int64(&it) == INT64_MIN) {
            exit(2);
        }
        BSON_APPEND_BOOL(out, "accepted", mongoc_cursor_set_limit(*cursor, bson_iter_int64(&it)));
    } else if (!strcmp(api, "mongoc_cursor_get_limit")) {
        BSON_APPEND_INT64(out, "limit", mongoc_cursor_get_limit(*cursor));
    } else if (!strcmp(api, "mongoc_cursor_set_batch_size")) {
        bson_iter_t it;
        if (!bson_iter_init_find(&it, req, "batchSize") || !BSON_ITER_HOLDS_INT32(&it) ||
            bson_iter_int32(&it) < 0) {
            exit(2);
        }
        mongoc_cursor_set_batch_size(*cursor, (uint32_t) bson_iter_int32(&it));
    } else if (!strcmp(api, "mongoc_cursor_get_batch_size")) {
        BSON_APPEND_INT64(out, "batchSize", mongoc_cursor_get_batch_size(*cursor));
    } else if (!strcmp(api, "mongoc_cursor_set_max_await_time_ms")) {
        bson_iter_t it;
        if (!bson_iter_init_find(&it, req, "milliseconds") || !BSON_ITER_HOLDS_INT32(&it) ||
            bson_iter_int32(&it) < 0) {
            exit(2);
        }
        mongoc_cursor_set_max_await_time_ms(*cursor, (uint32_t) bson_iter_int32(&it));
    } else if (!strcmp(api, "mongoc_cursor_get_max_await_time_ms")) {
        BSON_APPEND_INT64(out, "milliseconds", mongoc_cursor_get_max_await_time_ms(*cursor));
    } else if (!strcmp(api, "mongoc_cursor_destroy")) {
        mongoc_cursor_destroy(*cursor);
        *cursor = NULL;
    } else {
        return false;
    }
    return true;
}
