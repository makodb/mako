/* Single-collection bulk API. The driver owns the grouping of operations. */
#include "driver.h"
#include <stdlib.h>
#include <string.h>

static bool boolean_field(const bson_t *req, const char *key) {
    bson_iter_t it;
    if (!bson_iter_init_find(&it, req, key) || !BSON_ITER_HOLDS_BOOL(&it)) exit(2);
    return bson_iter_bool(&it);
}

static void note_error(bson_t *out, const bson_error_t *error) {
    BSON_APPEND_UTF8(out, "domain", error->domain == MONGOC_ERROR_SERVER ? "server" : "other");
    BSON_APPEND_BOOL(out, "streamSocket", error->domain == MONGOC_ERROR_STREAM &&
                     error->code == MONGOC_ERROR_STREAM_SOCKET);
    BSON_APPEND_BOOL(out, "writeConcern", error->domain == MONGOC_ERROR_WRITE_CONCERN);
    BSON_APPEND_BOOL(out, "invalidArgument", error->domain == MONGOC_ERROR_COMMAND &&
                     error->code == MONGOC_ERROR_COMMAND_INVALID_ARG);
    BSON_APPEND_INT32(out, "code", (int32_t) error->code);
    BSON_APPEND_UTF8(out, "message", error->message);
}

#define CALL(name) (!strcmp(api, "mongoc_bulk_operation_" #name))

static void queue_model(mongoc_bulk_operation_t *b, const char *api, const bson_t *req, bson_t *out) {
    bson_error_t err = {0};
    bson_t opts, q, doc;
    subdoc(req, "opts", &opts);
    subdoc(req, "selector", &q);
    subdoc(req, "document", &doc);
    if (bson_has_field(req, "opts")) {
        bool queued;
        if (CALL(insert_with_opts)) {
            queued = mongoc_bulk_operation_insert_with_opts(b, &doc, &opts, &err);
        } else if (CALL(remove_one_with_opts)) {
            queued = mongoc_bulk_operation_remove_one_with_opts(b, &q, &opts, &err);
        } else if (CALL(remove_many_with_opts)) {
            queued = mongoc_bulk_operation_remove_many_with_opts(b, &q, &opts, &err);
        } else if (CALL(update_one_with_opts)) {
            queued = mongoc_bulk_operation_update_one_with_opts(b, &q, &doc, &opts, &err);
        } else if (CALL(update_many_with_opts)) {
            queued = mongoc_bulk_operation_update_many_with_opts(b, &q, &doc, &opts, &err);
        } else if (CALL(replace_one_with_opts)) {
            queued = mongoc_bulk_operation_replace_one_with_opts(b, &q, &doc, &opts, &err);
        } else {
            exit(2);
        }
        BSON_APPEND_BOOL(out, "queued", queued);
        if (!queued) note_error(out, &err);
    } else if (CALL(insert)) {
        mongoc_bulk_operation_insert(b, &doc);
    } else if (CALL(remove_one)) {
        mongoc_bulk_operation_remove_one(b, &q);
    } else if (CALL(remove)) {
        mongoc_bulk_operation_remove(b, &q);
    } else if (CALL(update_one)) {
        mongoc_bulk_operation_update_one(b, &q, &doc, boolean_field(req, "upsert"));
    } else if (CALL(update)) {
        mongoc_bulk_operation_update(b, &q, &doc, boolean_field(req, "upsert"));
    } else if (CALL(replace_one)) {
        mongoc_bulk_operation_replace_one(b, &q, &doc, boolean_field(req, "upsert"));
    } else {
        exit(2);
    }
    bson_destroy(&opts);
    bson_destroy(&q);
    bson_destroy(&doc);
}

bool invoke_collection_bulk(mongoc_client_t *client, mongoc_client_session_t *session, uint32_t selected,
                            mongoc_bulk_operation_t **bulk, const bson_t *req, bson_t *out) {
    const char *api = text(req, "api");
    if (!strcmp(api, "mongoc_collection_create_bulk_operation_with_opts")) {
        if (*bulk) exit(2);
        mongoc_collection_t *coll = mongoc_client_get_collection(client, "contract", text(req, "collection"));
        collection_concern(coll, req, out);
        bson_t opts;
        if (bson_has_field(req, "useSession")) {
            bson_t view;
            subdoc(req, "opts", &view);
            bson_copy_to(&view, &opts);
            bson_destroy(&view);
            if (!session || !mongoc_client_session_append(session, &opts, NULL)) exit(2);
        } else {
            subdoc(req, "opts", &opts);
        }
        *bulk = mongoc_collection_create_bulk_operation_with_opts(coll, &opts);
        BSON_APPEND_BOOL(out, "created", *bulk != NULL);
        mongoc_collection_destroy(coll);
        bson_destroy(&opts);
        return true;
    }
    if (strncmp(api, "mongoc_bulk_operation_", strlen("mongoc_bulk_operation_"))) return false;
    mongoc_bulk_operation_t *b = *bulk;
    bson_iter_t it;
    if (CALL(new)) {
        if (b) exit(2);
        *bulk = mongoc_bulk_operation_new(boolean_field(req, "ordered"));
        BSON_APPEND_BOOL(out, "created", *bulk != NULL);
    } else if (!b) {
        exit(2);
    } else if (CALL(set_client)) {
        mongoc_bulk_operation_set_client(b, client);
    } else if (CALL(set_client_session)) {
        if (!session) exit(2);
        mongoc_bulk_operation_set_client_session(b, session);
    } else if (CALL(set_database)) {
        mongoc_bulk_operation_set_database(b, text(req, "value"));
    } else if (CALL(set_collection)) {
        mongoc_bulk_operation_set_collection(b, text(req, "value"));
    } else if (CALL(set_write_concern)) {
        if (!bson_iter_init_find(&it, req, "value") || !BSON_ITER_HOLDS_INT32(&it)) exit(2);
        mongoc_write_concern_t *wc = mongoc_write_concern_new();
        mongoc_write_concern_set_w(wc, bson_iter_int32(&it));
        mongoc_bulk_operation_set_write_concern(b, wc);
        mongoc_write_concern_destroy(wc);
    } else if (CALL(set_comment)) {
        if (!bson_iter_init_find(&it, req, "value")) exit(2);
        mongoc_bulk_operation_set_comment(b, bson_iter_value(&it));
    } else if (CALL(set_let)) {
        bson_t let;
        subdoc(req, "value", &let);
        mongoc_bulk_operation_set_let(b, &let);
        bson_destroy(&let);
    } else if (CALL(set_server_id)) {
        if (!selected) exit(2);
        mongoc_bulk_operation_set_server_id(b, selected);
    } else if (CALL(set_bypass_document_validation)) {
        mongoc_bulk_operation_set_bypass_document_validation(b, boolean_field(req, "value"));
    } else if (CALL(get_bypass_document_validation)) {
        BSON_APPEND_BOOL(out, "value", mongoc_bulk_operation_get_bypass_document_validation(b));
    } else if (CALL(get_comment)) {
        BSON_APPEND_VALUE(out, "value", mongoc_bulk_operation_get_comment(b));
    } else if (CALL(get_let)) {
        BSON_APPEND_DOCUMENT(out, "value", mongoc_bulk_operation_get_let(b));
    } else if (CALL(get_write_concern)) {
        const mongoc_write_concern_t *wc = mongoc_bulk_operation_get_write_concern(b);
        if (wc) BSON_APPEND_INT32(out, "value", mongoc_write_concern_get_w(wc));
    } else if (CALL(get_database)) {
        BSON_APPEND_UTF8(out, "value", mongoc_bulk_operation_get_database(b));
    } else if (CALL(get_collection)) {
        BSON_APPEND_UTF8(out, "value", mongoc_bulk_operation_get_collection(b));
    } else if (CALL(get_server_id)) {
        BSON_APPEND_INT64(out, "value", (int64_t) mongoc_bulk_operation_get_server_id(b));
    } else if (CALL(execute)) {
        bson_t reply;
        bson_error_t err = {0};
        uint32_t server = mongoc_bulk_operation_execute(b, &reply, &err);
        BSON_APPEND_INT64(out, "server", (int64_t) server);
        BSON_APPEND_DOCUMENT(out, "reply", &reply);
        if (!server) note_error(out, &err);
        if (!server && bson_has_field(req, "selectionCheck")) {
            BSON_APPEND_BOOL(out, "selectionFailure", err.domain == MONGOC_ERROR_SERVER_SELECTION &&
                                                     err.code == MONGOC_ERROR_SERVER_SELECTION_FAILURE);
        }
        bson_destroy(&reply);
    } else if (CALL(destroy)) {
        mongoc_bulk_operation_destroy(b);
        *bulk = NULL;
    } else {
        queue_model(b, api, req, out);
    }
    return true;
}
