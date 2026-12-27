/* The stream and its cached token are owned by this libmongoc client. */
#include "driver.h"
#include <stdlib.h>
#include <string.h>

bool invoke_stream(mongoc_client_t *client, mongoc_change_stream_t **stream,
                   const bson_t *req, bson_t *output) {
    const char *api = text(req, "api");
    bool ok = true;
    if (!strcmp(api, "mongoc_collection_watch") || !strcmp(api, "mongoc_database_watch") ||
        !strcmp(api, "mongoc_client_watch")) {
        if (*stream) {
            exit(2);
        }
        bson_t pipeline, opts;
        subdoc(req, "pipeline", &pipeline);
        subdoc(req, "opts", &opts);
        mongoc_read_concern_t *concern = NULL;
        if (bson_has_field(req, "watchConcern")) {
            const char *level = text(req, "watchConcern");
            if (strcmp(level, "majority") && strcmp(level, "local") && strcmp(level, "linearizable")) exit(2);
            concern = mongoc_read_concern_new();
            if (!mongoc_read_concern_set_level(concern, level)) exit(2);
        }
        if (!strcmp(api, "mongoc_collection_watch")) {
            mongoc_collection_t *coll = mongoc_client_get_collection(client, "contract", text(req, "collection"));
            if (bson_has_field(req, "watchPreference")) {
                const char *mode = text(req, "watchPreference");
                mongoc_read_mode_t read_mode;
                if (!strcmp(mode, "primary")) read_mode = MONGOC_READ_PRIMARY;
                else if (!strcmp(mode, "secondary")) read_mode = MONGOC_READ_SECONDARY;
                else if (!strcmp(mode, "nearest")) read_mode = MONGOC_READ_NEAREST;
                else exit(2);
                mongoc_read_prefs_t *prefs = mongoc_read_prefs_new(read_mode);
                mongoc_collection_set_read_prefs(coll, prefs);
                mongoc_read_prefs_destroy(prefs);
            }
            if (concern) mongoc_collection_set_read_concern(coll, concern);
            *stream = mongoc_collection_watch(coll, &pipeline, &opts);
            mongoc_collection_destroy(coll);
        } else if (!strcmp(api, "mongoc_database_watch")) {
            mongoc_database_t *db = mongoc_client_get_database(client, text(req, "database"));
            if (concern) mongoc_database_set_read_concern(db, concern);
            *stream = mongoc_database_watch(db, &pipeline, &opts);
            mongoc_database_destroy(db);
        } else {
            mongoc_read_concern_t *old = NULL;
            if (concern) {
                old = mongoc_read_concern_copy(mongoc_client_get_read_concern(client));
                mongoc_client_set_read_concern(client, concern);
            }
            *stream = mongoc_client_watch(client, &pipeline, &opts);
            if (concern) {
                mongoc_client_set_read_concern(client, old);
                mongoc_read_concern_destroy(old);
            }
        }
        if (concern) mongoc_read_concern_destroy(concern);
        ok = *stream != NULL;
        bson_destroy(&opts);
        bson_destroy(&pipeline);
    } else if (!*stream) {
        return false;
    } else if (!strcmp(api, "mongoc_change_stream_next")) {
        const bson_t *event = NULL;
        const bool routed = bson_has_field(req, "awaitRoutedEvent");
        const int limit = (routed || bson_has_field(req, "iterateWatch") || bson_has_field(req, "observeResume")) ? 64 : 1;
        bson_t tokens = BSON_INITIALIZER;
        for (int i = 0; i < limit; i++) {
            ok = mongoc_change_stream_next(*stream, &event);
            if (ok || i + 1 == limit || mongoc_change_stream_error_document(*stream, NULL, NULL)) break;
            if (routed) {
                const bson_t *cached = mongoc_change_stream_get_resume_token(*stream);
                if (cached) append_doc(&tokens, (uint32_t)i, cached);
                else break;
            }
        }
        if (routed) BSON_APPEND_ARRAY(output, "pendingTokens", &tokens);
        bson_destroy(&tokens);
        if (ok) {
            BSON_APPEND_DOCUMENT(output, "event", event);
        }
    } else if (!strcmp(api, "mongoc_change_stream_get_resume_token")) {
        const bson_t *token = mongoc_change_stream_get_resume_token(*stream);
        if (token) {
            BSON_APPEND_DOCUMENT(output, "token", token);
        } else {
            BSON_APPEND_NULL(output, "token");
        }
    } else if (!strcmp(api, "mongoc_change_stream_error_document")) {
        const bson_t *reply = NULL;
        bson_error_t error = {0};
        bool failed = mongoc_change_stream_error_document(*stream, &error, &reply);
        BSON_APPEND_BOOL(output, "hasError", failed);
        if (failed) {
            if (bson_has_field(req, "sessionWatch")) command_issue(output, &error);
            BSON_APPEND_UTF8(output, "message", error.message);
            BSON_APPEND_INT32(output, "code", (int32_t)error.code);
            BSON_APPEND_UTF8(output, "domain", error.domain == MONGOC_ERROR_SERVER ? "server" : "other");
        }
        if (reply) {
            BSON_APPEND_DOCUMENT(output, "reply", reply);
        }
    } else if (!strcmp(api, "mongoc_change_stream_destroy")) {
        mongoc_change_stream_destroy(*stream);
        *stream = NULL;
    } else {
        return false;
    }
    BSON_APPEND_BOOL(output, "success", ok);
    return true;
}
