/* Inspect the handle before calling next. Command monitoring stays on the real client. */
#include "driver.h"
#include <stdlib.h>
#include <string.h>

void inspect_namespace(mongoc_client_t *client, const bson_t *req, bson_t *out) {
    const char *name = text(req, "database");
    const char *api = text(req, "api");
    mongoc_database_t *db = mongoc_client_get_database(client, name);
    if (!db) exit(2);
    BSON_APPEND_UTF8(out, "databaseName", mongoc_database_get_name(db));
    mongoc_collection_t *coll = NULL;
    if (bson_has_field(req, "collection")) {
        coll = mongoc_client_get_collection(client, name, text(req, "collection"));
        if (!coll) exit(2);
        BSON_APPEND_UTF8(out, "collectionName", mongoc_collection_get_name(coll));
    }
    bson_error_t error = {0};
    const bson_t empty = BSON_INITIALIZER;
    mongoc_cursor_t *cursor = NULL;
    bool ok = false;
    bool check_cursor = false;
    if (!strcmp(api, "mongoc_collection_find_with_opts") && coll) {
        check_cursor = true;
        cursor = mongoc_collection_find_with_opts(coll, &empty, NULL, NULL);
    } else if (!strcmp(api, "mongoc_collection_aggregate") && coll) {
        check_cursor = true;
        cursor = mongoc_collection_aggregate(coll, MONGOC_QUERY_NONE, &empty, NULL, NULL);
    } else if (!strcmp(api, "mongoc_collection_find_indexes_with_opts") && coll) {
        check_cursor = true;
        cursor = mongoc_collection_find_indexes_with_opts(coll, NULL);
    } else if (!strcmp(api, "mongoc_database_aggregate")) {
        check_cursor = true;
        cursor = mongoc_database_aggregate(db, &empty, NULL, NULL);
    } else if (!strcmp(api, "mongoc_database_find_collections_with_opts")) {
        check_cursor = true;
        cursor = mongoc_database_find_collections_with_opts(db, NULL);
    } else if (!strcmp(api, "mongoc_client_command_simple") || !strcmp(api, "mongoc_database_command_simple")) {
        bson_t cmd;
        subdoc(req, "command", &cmd);
        ok = !strcmp(api, "mongoc_client_command_simple")
           ? mongoc_client_command_simple(client, name, &cmd, NULL, NULL, &error)
           : mongoc_database_command_simple(db, &cmd, NULL, NULL, &error);
        bson_destroy(&cmd);
    } else if (!strcmp(api, "mongoc_collection_insert_one") && coll) {
        bson_t doc;
        subdoc(req, "document", &doc);
        ok = mongoc_collection_insert_one(coll, &doc, NULL, NULL, &error);
        bson_destroy(&doc);
    } else if (!strcmp(api, "mongoc_collection_drop") && coll) {
        ok = mongoc_collection_drop(coll, &error);
    } else if (!strcmp(api, "mongoc_collection_watch") && coll) {
        mongoc_change_stream_t *stream = mongoc_collection_watch(coll, &empty, NULL);
        BSON_APPEND_BOOL(out, "streamCreated", stream != NULL);
        if (stream) {
            ok = !mongoc_change_stream_error_document(stream, &error, NULL);
            mongoc_change_stream_destroy(stream);
        }
    } else if (!strcmp(api, "mongoc_collection_rename") && coll) {
        ok = mongoc_collection_rename(coll, text(req, "toDatabase"), text(req, "toCollection"), false, &error);
    } else if (!strcmp(api, "mongoc_client_get_gridfs")) {
        mongoc_gridfs_t *grid = mongoc_client_get_gridfs(client, name, text(req, "prefix"), &error);
        ok = grid != NULL;
        if (grid) mongoc_gridfs_destroy(grid);
    } else {
        exit(2);
    }
    if (check_cursor) {
        BSON_APPEND_BOOL(out, "cursorCreated", cursor != NULL);
        if (cursor) {
            ok = !mongoc_cursor_error(cursor, &error);
            mongoc_cursor_destroy(cursor);
        }
    }
    BSON_APPEND_BOOL(out, "success", ok);
    if (!ok) {
        bson_t issue;
        BSON_APPEND_DOCUMENT_BEGIN(out, "error", &issue);
        BSON_APPEND_BOOL(&issue, "invalidNamespace", error.domain == MONGOC_ERROR_NAMESPACE &&
                         error.code == MONGOC_ERROR_NAMESPACE_INVALID);
        BSON_APPEND_UTF8(&issue, "message", error.message);
        bson_append_document_end(out, &issue);
    }
    if (coll) mongoc_collection_destroy(coll);
    mongoc_database_destroy(db);
}
