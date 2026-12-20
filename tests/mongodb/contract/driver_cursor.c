/* Keep one cursor alive across explicit API calls. Local getters do not
 * trigger iteration. The command monitor records any network activity. */
#include "driver.h"
#include <stdlib.h>
#include <string.h>

bool invoke_cursor(mongoc_client_t *client, mongoc_cursor_t **cursor,
                   const bson_t *req, bson_t *out) {
    const char *api = text(req, "api");
    if (!strcmp(api, "mongoc_database_create_collection")) {
        bson_t opts;
        bson_error_t error = {0};
        subdoc(req, "opts", &opts);
        mongoc_database_t *db = mongoc_client_get_database(client, "contract");
        mongoc_collection_t *coll = mongoc_database_create_collection(db, text(req, "collection"), &opts, &error);
        BSON_APPEND_BOOL(out, "success", coll != NULL);
        if (coll) {
            mongoc_collection_destroy(coll);
        } else {
            BSON_APPEND_UTF8(out, "error", error.message);
        }
        mongoc_database_destroy(db);
        bson_destroy(&opts);
    } else if (!strcmp(api, "mongoc_collection_find_with_opts") && bson_has_field(req, "keepCursor")) {
        if (*cursor) {
            exit(2);
        }
        bson_t opts, filter;
        subdoc(req, "opts", &opts);
        subdoc(req, "filter", &filter);
        mongoc_collection_t *coll = mongoc_client_get_collection(client, "contract", text(req, "collection"));
        *cursor = mongoc_collection_find_with_opts(coll, &filter, &opts, NULL);
        BSON_APPEND_BOOL(out, "success", *cursor != NULL);
        mongoc_collection_destroy(coll);
        bson_destroy(&filter);
        bson_destroy(&opts);
    } else if (!*cursor) {
        return false;
    } else if (!strcmp(api, "mongoc_cursor_next")) {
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
            BSON_APPEND_UTF8(out, "message", error.message);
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
