/* Marshal public API inputs and observations. Do not infer results from APM events. */
#include "driver.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static void append_model(mongoc_bulkwrite_t *bulk, const bson_t *model) {
    bson_iter_t it;
    if (!bson_iter_init(&it, model) || !bson_iter_next(&it)) {
        exit(2);
    }
    const char *method = bson_iter_key(&it);
    bson_t args, filter, change;
    subdoc(model, method, &args);
    const char *ns = text(&args, "namespace");
    subdoc(&args, "filter", &filter);
    subdoc(&args, !strcmp(method, "insertOne") ? "document" :
                  !strcmp(method, "replaceOne") ? "replacement" : "update", &change);
    bool upsert = bson_iter_init_find(&it, &args, "upsert");
    bson_t collation, arrays, sort;
    subdoc(&args, "collation", &collation);
    subdoc(&args, "arrayFilters", &arrays);
    subdoc(&args, "sort", &sort);
    bson_iter_t index;
    const bson_value_t *hint = bson_iter_init_find(&index, &args, "hint") ? bson_iter_value(&index) : NULL;
    bson_error_t error = {0};
    bool ok;
    if (!strcmp(method, "insertOne")) {
        ok = mongoc_bulkwrite_append_insertone(bulk, ns, &change, NULL, &error);
    } else if (!strcmp(method, "updateOne")) {
        mongoc_bulkwrite_updateoneopts_t *opts = mongoc_bulkwrite_updateoneopts_new();
        if (upsert) {
            mongoc_bulkwrite_updateoneopts_set_upsert(opts, bson_iter_bool(&it));
        }
        if (!bson_empty(&collation)) mongoc_bulkwrite_updateoneopts_set_collation(opts, &collation);
        if (hint) mongoc_bulkwrite_updateoneopts_set_hint(opts, hint);
        if (!bson_empty(&arrays)) mongoc_bulkwrite_updateoneopts_set_arrayfilters(opts, &arrays);
        if (!bson_empty(&sort)) mongoc_bulkwrite_updateoneopts_set_sort(opts, &sort);
        ok = mongoc_bulkwrite_append_updateone(bulk, ns, &filter, &change, opts, &error);
        mongoc_bulkwrite_updateoneopts_destroy(opts);
    } else if (!strcmp(method, "updateMany")) {
        mongoc_bulkwrite_updatemanyopts_t *opts = mongoc_bulkwrite_updatemanyopts_new();
        if (upsert) {
            mongoc_bulkwrite_updatemanyopts_set_upsert(opts, bson_iter_bool(&it));
        }
        if (!bson_empty(&collation)) mongoc_bulkwrite_updatemanyopts_set_collation(opts, &collation);
        if (hint) mongoc_bulkwrite_updatemanyopts_set_hint(opts, hint);
        if (!bson_empty(&arrays)) mongoc_bulkwrite_updatemanyopts_set_arrayfilters(opts, &arrays);
        ok = mongoc_bulkwrite_append_updatemany(bulk, ns, &filter, &change, opts, &error);
        mongoc_bulkwrite_updatemanyopts_destroy(opts);
    } else if (!strcmp(method, "replaceOne")) {
        mongoc_bulkwrite_replaceoneopts_t *opts = mongoc_bulkwrite_replaceoneopts_new();
        if (upsert) {
            mongoc_bulkwrite_replaceoneopts_set_upsert(opts, bson_iter_bool(&it));
        }
        if (!bson_empty(&collation)) mongoc_bulkwrite_replaceoneopts_set_collation(opts, &collation);
        if (hint) mongoc_bulkwrite_replaceoneopts_set_hint(opts, hint);
        if (!bson_empty(&sort)) mongoc_bulkwrite_replaceoneopts_set_sort(opts, &sort);
        ok = mongoc_bulkwrite_append_replaceone(bulk, ns, &filter, &change, opts, &error);
        mongoc_bulkwrite_replaceoneopts_destroy(opts);
    } else if (!strcmp(method, "deleteOne")) {
        mongoc_bulkwrite_deleteoneopts_t *opts = mongoc_bulkwrite_deleteoneopts_new();
        if (!bson_empty(&collation)) mongoc_bulkwrite_deleteoneopts_set_collation(opts, &collation);
        if (hint) mongoc_bulkwrite_deleteoneopts_set_hint(opts, hint);
        ok = mongoc_bulkwrite_append_deleteone(bulk, ns, &filter, opts, &error);
        mongoc_bulkwrite_deleteoneopts_destroy(opts);
    } else if (!strcmp(method, "deleteMany")) {
        mongoc_bulkwrite_deletemanyopts_t *opts = mongoc_bulkwrite_deletemanyopts_new();
        if (!bson_empty(&collation)) mongoc_bulkwrite_deletemanyopts_set_collation(opts, &collation);
        if (hint) mongoc_bulkwrite_deletemanyopts_set_hint(opts, hint);
        ok = mongoc_bulkwrite_append_deletemany(bulk, ns, &filter, opts, &error);
        mongoc_bulkwrite_deletemanyopts_destroy(opts);
    } else {
        exit(2);
    }
    if (!ok) {
        fprintf(stderr, "%s append failed: %s\n", method, error.message);
        exit(2);
    }
    bson_destroy(&change);
    bson_destroy(&sort);
    bson_destroy(&arrays);
    bson_destroy(&collation);
    bson_destroy(&filter);
    bson_destroy(&args);
}

static void observe_result(bson_t *output, const mongoc_bulkwriteresult_t *res) {
    bson_t value = BSON_INITIALIZER;
    BSON_APPEND_INT64(&value, "insertedCount", mongoc_bulkwriteresult_insertedcount(res));
    BSON_APPEND_INT64(&value, "upsertedCount", mongoc_bulkwriteresult_upsertedcount(res));
    BSON_APPEND_INT64(&value, "matchedCount", mongoc_bulkwriteresult_matchedcount(res));
    BSON_APPEND_INT64(&value, "modifiedCount", mongoc_bulkwriteresult_modifiedcount(res));
    BSON_APPEND_INT64(&value, "deletedCount", mongoc_bulkwriteresult_deletedcount(res));
    const bson_t *inserts = mongoc_bulkwriteresult_insertresults(res);
    const bson_t *updates = mongoc_bulkwriteresult_updateresults(res);
    const bson_t *deletes = mongoc_bulkwriteresult_deleteresults(res);
    if (inserts) BSON_APPEND_DOCUMENT(&value, "insertResults", inserts);
    if (updates) BSON_APPEND_DOCUMENT(&value, "updateResults", updates);
    if (deletes) BSON_APPEND_DOCUMENT(&value, "deleteResults", deletes);
    BSON_APPEND_DOCUMENT(output, "result", &value);
    bson_destroy(&value);
}

void invoke_bulk(mongoc_client_t *client, mongoc_client_session_t *session,
                 const bson_t *req, bson_t *output) {
    mongoc_bulkwrite_t *bulk = mongoc_client_bulkwrite_new(client);
    mongoc_bulkwriteopts_t *opts = mongoc_bulkwriteopts_new();
    bson_t extra = BSON_INITIALIZER;
    if (bson_has_field(req, "resultPageSize")) {
        bson_iter_t size;
        if (session || !bson_iter_init_find(&size, req, "resultPageSize") || !BSON_ITER_HOLDS_INT32(&size) ||
            bson_iter_int32(&size) != 1 || !bson_has_field(req, "observeAttempts")) exit(2);
        bson_t cursor;
        BSON_APPEND_DOCUMENT_BEGIN(&extra, "cursor", &cursor);
        BSON_APPEND_INT32(&cursor, "batchSize", 1);
        bson_append_document_end(&extra, &cursor);
        mongoc_bulkwriteopts_set_extra(opts, &extra);
    }
    if (bson_has_field(req, "useSession")) {
        if (!session) {
            exit(2);
        }
        mongoc_bulkwrite_set_session(bulk, session);
    }
    if (bson_has_field(req, "writeConcern") || bson_has_field(req, "opts")) {
        bson_t args, wc;
        subdoc(req, "opts", &args);
        subdoc(bson_has_field(req, "writeConcern") ? req : &args, "writeConcern", &wc);
        bson_iter_t level;
        if (bson_count_keys(&wc) != 1 || !bson_iter_init_find(&level, &wc, "w")) {
            exit(2);
        }
        mongoc_write_concern_t *concern = mongoc_write_concern_new();
        if (BSON_ITER_HOLDS_UTF8(&level) && !strcmp(bson_iter_utf8(&level, NULL), "majority")) {
            mongoc_write_concern_set_wmajority(concern, 0);
        } else if (BSON_ITER_HOLDS_INT32(&level) &&
                   (bson_iter_int32(&level) == 0 || bson_iter_int32(&level) == 1)) {
            mongoc_write_concern_set_w(concern, bson_iter_int32(&level));
        } else {
            exit(2);
        }
        mongoc_bulkwriteopts_set_writeconcern(opts, concern);
        mongoc_write_concern_destroy(concern);
        bson_destroy(&wc);
        bson_destroy(&args);
    }
    bson_iter_t it;
    if (bson_iter_init_find(&it, req, "comment")) {
        mongoc_bulkwriteopts_set_comment(opts, bson_iter_value(&it));
    }
    if (bson_iter_init_find(&it, req, "bypassDocumentValidation")) {
        mongoc_bulkwriteopts_set_bypassdocumentvalidation(opts, bson_iter_bool(&it));
    }
    if (bson_has_field(req, "let")) {
        bson_t variables;
        subdoc(req, "let", &variables);
        mongoc_bulkwriteopts_set_let(opts, &variables);
        bson_destroy(&variables);
    }
    if (bson_iter_init_find(&it, req, "ordered")) {
        mongoc_bulkwriteopts_set_ordered(opts, bson_iter_bool(&it));
    }
    if (bson_iter_init_find(&it, req, "verboseResults")) {
        mongoc_bulkwriteopts_set_verboseresults(opts, bson_iter_bool(&it));
    }
    int32_t copies = 1;
    if (bson_iter_init_find(&it, req, "repeatModel")) {
        if (!BSON_ITER_HOLDS_INT32(&it)) exit(2);
        copies = bson_iter_int32(&it);
        if (copies != 100000 && copies != 100001) exit(2);
    }
    bson_t items;
    subdoc(req, "models", &items);
    const bool prefix = bson_iter_init_find(&it, req, "repeatPrefix");
    if (prefix && (copies != 1 || !BSON_ITER_HOLDS_INT32(&it) || bson_iter_int32(&it) != 100000 ||
                   bson_count_keys(&items) != 2)) exit(2);
    if (copies > 1 && bson_count_keys(&items) != 1) exit(2);
    if (prefix) copies = 100000;
    bson_iter_init(&it, &items);
    while (bson_iter_next(&it)) {
        bson_t model;
        subdoc(&items, bson_iter_key(&it), &model);
        for (int32_t i = 0; i < copies; ++i) append_model(bulk, &model);
        copies = 1;
        bson_destroy(&model);
    }
    bson_destroy(&items);
    mongoc_bulkwritereturn_t ret = mongoc_bulkwrite_execute(bulk, opts);
    BSON_APPEND_BOOL(output, "success", !ret.exc);
    if (bson_has_field(req, "checkAcknowledged")) {
        bson_error_t error = {0};
        mongoc_bulkwrite_check_acknowledged_t ack = mongoc_bulkwrite_check_acknowledged(bulk, &error);
        if (ack.is_ok) BSON_APPEND_BOOL(output, "acknowledged", ack.is_acknowledged);
    }
    if (ret.res) {
        observe_result(output, ret.res);
        mongoc_bulkwriteresult_destroy(ret.res);
    }
    if (ret.exc) {
        bson_t exc = BSON_INITIALIZER;
        bson_error_t error = {0};
        bool failed = mongoc_bulkwriteexception_error(ret.exc, &error);
        BSON_APPEND_BOOL(&exc, "topLevelError", failed);
        if (failed) {
            const char *domain = error.domain == MONGOC_ERROR_SERVER ? "server" :
                                 error.domain == MONGOC_ERROR_COMMAND ? "command" : "other";
            BSON_APPEND_UTF8(&exc, "domain", domain);
            if (bson_has_field(req, "selectionCheck")) {
                BSON_APPEND_BOOL(&exc, "selectionFailure", error.domain == MONGOC_ERROR_SERVER_SELECTION &&
                                                          error.code == MONGOC_ERROR_SERVER_SELECTION_FAILURE);
            }
            if (error.domain == MONGOC_ERROR_STREAM) {
                BSON_APPEND_BOOL(&exc, "streamSocket", error.code == MONGOC_ERROR_STREAM_SOCKET);
            }
            BSON_APPEND_INT32(&exc, "code", (int32_t) error.code);
            BSON_APPEND_UTF8(&exc, "message", error.message);
            BSON_APPEND_BOOL(&exc, "invalidArgument", error.domain == MONGOC_ERROR_COMMAND &&
                                                       error.code == MONGOC_ERROR_COMMAND_INVALID_ARG);
        }
        if (failed || bson_has_field(req, "afterAttempt")) {
            BSON_APPEND_DOCUMENT(&exc, "errorReply", mongoc_bulkwriteexception_errorreply(ret.exc));
        }
        BSON_APPEND_DOCUMENT(&exc, "writeErrors", mongoc_bulkwriteexception_writeerrors(ret.exc));
        BSON_APPEND_DOCUMENT(&exc, "writeConcernErrors", mongoc_bulkwriteexception_writeconcernerrors(ret.exc));
        BSON_APPEND_DOCUMENT(output, "exception", &exc);
        bson_destroy(&exc);
        mongoc_bulkwriteexception_destroy(ret.exc);
    }
    mongoc_bulkwriteopts_destroy(opts);
    bson_destroy(&extra);
    mongoc_bulkwrite_destroy(bulk);
}
