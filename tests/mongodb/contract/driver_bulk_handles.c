/* Execute one public call at a time. Inputs die at the end of each call,
 * so option ownership and result lifetime are observable in later calls. */
#include "driver.h"
#include <stdlib.h>
#include <string.h>

bool bulk_handles_open(const bulk_handles_t *h) {
    return h->bulk || h->opts || h->insertone || h->updateone || h->updatemany ||
           h->replaceone || h->deleteone || h->deletemany || h->reply.res || h->reply.exc;
}

static void describe_error(bson_t *out, const bson_error_t *error) {
    BSON_APPEND_BOOL(out, "invalidArgument", error->domain == MONGOC_ERROR_COMMAND &&
                     error->code == MONGOC_ERROR_COMMAND_INVALID_ARG);
    BSON_APPEND_UTF8(out, "message", error->message);
}

#define IS(fn) (!strcmp(api, #fn))

static void append(bulk_handles_t *h, const char *api, const bson_t *req, bson_t *out) {
    const char *ns = text(req, "namespace");
    bson_t filter, doc;
    subdoc(req, "filter", &filter);
    subdoc(req, "value", &doc);
    bson_error_t err = {0};
    bool appended;
    if (IS(mongoc_bulkwrite_append_insertone)) {
        bson_iter_t it;
        int32_t count = 1;
        if (bson_iter_init_find(&it, req, "repeatAppend")) {
            if (!BSON_ITER_HOLDS_INT32(&it) || bson_iter_int32(&it) != 100000) exit(2);
            count = bson_iter_int32(&it);
        }
        int32_t accepted = 0;
        while (accepted < count && mongoc_bulkwrite_append_insertone(h->bulk, ns, &doc, h->insertone, &err)) {
            ++accepted;
        }
        appended = accepted == count;
        if (count > 1) BSON_APPEND_INT32(out, "acceptedCount", accepted);
    } else if (IS(mongoc_bulkwrite_append_updateone)) {
        appended = mongoc_bulkwrite_append_updateone(h->bulk, ns, &filter, &doc, h->updateone, &err);
    } else if (IS(mongoc_bulkwrite_append_updatemany)) {
        appended = mongoc_bulkwrite_append_updatemany(h->bulk, ns, &filter, &doc, h->updatemany, &err);
    } else if (IS(mongoc_bulkwrite_append_replaceone)) {
        appended = mongoc_bulkwrite_append_replaceone(h->bulk, ns, &filter, &doc, h->replaceone, &err);
    } else if (IS(mongoc_bulkwrite_append_deleteone)) {
        appended = mongoc_bulkwrite_append_deleteone(h->bulk, ns, &filter, h->deleteone, &err);
    } else if (IS(mongoc_bulkwrite_append_deletemany)) {
        appended = mongoc_bulkwrite_append_deletemany(h->bulk, ns, &filter, h->deletemany, &err);
    } else {
        exit(2);
    }
    BSON_APPEND_BOOL(out, "appended", appended);
    if (!appended) describe_error(out, &err);
    bson_destroy(&filter);
    bson_destroy(&doc);
}

static void set_option(bulk_handles_t *h, const char *api, uint32_t selected, const bson_t *req) {
    if (IS(mongoc_bulkwriteopts_set_serverid)) {
        if (!selected) exit(2);
        mongoc_bulkwriteopts_set_serverid(h->opts, selected);
        return;
    }
    bson_iter_t it;
    if (!bson_iter_init_find(&it, req, "value")) exit(2);
    const bson_value_t *v = bson_iter_value(&it);
    bson_t doc;
    if (BSON_ITER_HOLDS_DOCUMENT(&it) || BSON_ITER_HOLDS_ARRAY(&it)) {
        subdoc(req, "value", &doc);
    } else {
        bson_init(&doc);
    }
    if (IS(mongoc_bulkwriteopts_set_writeconcern)) {
        if (bson_count_keys(&doc) != 1 || strcmp(text(&doc, "w"), "majority")) exit(2);
        mongoc_write_concern_t *wc = mongoc_write_concern_new();
        mongoc_write_concern_set_wmajority(wc, 0);
        mongoc_bulkwriteopts_set_writeconcern(h->opts, wc);
        mongoc_write_concern_destroy(wc);
    } else if (IS(mongoc_bulkwriteopts_set_let)) {
        mongoc_bulkwriteopts_set_let(h->opts, &doc);
    } else if (IS(mongoc_bulkwriteopts_set_extra)) {
        mongoc_bulkwriteopts_set_extra(h->opts, &doc);
    } else if (IS(mongoc_bulkwriteopts_set_comment)) {
        mongoc_bulkwriteopts_set_comment(h->opts, v);
    } else if (IS(mongoc_bulkwriteopts_set_ordered)) {
        mongoc_bulkwriteopts_set_ordered(h->opts, bson_iter_bool(&it));
    } else if (IS(mongoc_bulkwriteopts_set_verboseresults)) {
        mongoc_bulkwriteopts_set_verboseresults(h->opts, bson_iter_bool(&it));
    } else if (IS(mongoc_bulkwriteopts_set_bypassdocumentvalidation)) {
        mongoc_bulkwriteopts_set_bypassdocumentvalidation(h->opts, bson_iter_bool(&it));
    } else if (IS(mongoc_bulkwrite_updateoneopts_set_arrayfilters)) {
        mongoc_bulkwrite_updateoneopts_set_arrayfilters(h->updateone, &doc);
    } else if (IS(mongoc_bulkwrite_updateoneopts_set_collation)) {
        mongoc_bulkwrite_updateoneopts_set_collation(h->updateone, &doc);
    } else if (IS(mongoc_bulkwrite_updateoneopts_set_hint)) {
        mongoc_bulkwrite_updateoneopts_set_hint(h->updateone, v);
    } else if (IS(mongoc_bulkwrite_updateoneopts_set_upsert)) {
        mongoc_bulkwrite_updateoneopts_set_upsert(h->updateone, bson_iter_bool(&it));
    } else if (IS(mongoc_bulkwrite_updateoneopts_set_sort)) {
        mongoc_bulkwrite_updateoneopts_set_sort(h->updateone, &doc);
    } else if (IS(mongoc_bulkwrite_updatemanyopts_set_arrayfilters)) {
        mongoc_bulkwrite_updatemanyopts_set_arrayfilters(h->updatemany, &doc);
    } else if (IS(mongoc_bulkwrite_updatemanyopts_set_collation)) {
        mongoc_bulkwrite_updatemanyopts_set_collation(h->updatemany, &doc);
    } else if (IS(mongoc_bulkwrite_updatemanyopts_set_hint)) {
        mongoc_bulkwrite_updatemanyopts_set_hint(h->updatemany, v);
    } else if (IS(mongoc_bulkwrite_updatemanyopts_set_upsert)) {
        mongoc_bulkwrite_updatemanyopts_set_upsert(h->updatemany, bson_iter_bool(&it));
    } else if (IS(mongoc_bulkwrite_replaceoneopts_set_collation)) {
        mongoc_bulkwrite_replaceoneopts_set_collation(h->replaceone, &doc);
    } else if (IS(mongoc_bulkwrite_replaceoneopts_set_hint)) {
        mongoc_bulkwrite_replaceoneopts_set_hint(h->replaceone, v);
    } else if (IS(mongoc_bulkwrite_replaceoneopts_set_upsert)) {
        mongoc_bulkwrite_replaceoneopts_set_upsert(h->replaceone, bson_iter_bool(&it));
    } else if (IS(mongoc_bulkwrite_replaceoneopts_set_sort)) {
        mongoc_bulkwrite_replaceoneopts_set_sort(h->replaceone, &doc);
    } else if (IS(mongoc_bulkwrite_deleteoneopts_set_collation)) {
        mongoc_bulkwrite_deleteoneopts_set_collation(h->deleteone, &doc);
    } else if (IS(mongoc_bulkwrite_deleteoneopts_set_hint)) {
        mongoc_bulkwrite_deleteoneopts_set_hint(h->deleteone, v);
    } else if (IS(mongoc_bulkwrite_deletemanyopts_set_collation)) {
        mongoc_bulkwrite_deletemanyopts_set_collation(h->deletemany, &doc);
    } else if (IS(mongoc_bulkwrite_deletemanyopts_set_hint)) {
        mongoc_bulkwrite_deletemanyopts_set_hint(h->deletemany, v);
    } else {
        exit(2);
    }
    bson_destroy(&doc);
}

static void nullable_document(bson_t *out, const bson_t *value) {
    if (value) BSON_APPEND_DOCUMENT(out, "value", value);
    else BSON_APPEND_NULL(out, "value");
}

static void observe(mongoc_bulkwritereturn_t reply, const char *api, bson_t *out) {
    if (IS(mongoc_bulkwriteresult_insertedcount)) {
        BSON_APPEND_INT64(out, "value", mongoc_bulkwriteresult_insertedcount(reply.res));
    } else if (IS(mongoc_bulkwriteresult_upsertedcount)) {
        BSON_APPEND_INT64(out, "value", mongoc_bulkwriteresult_upsertedcount(reply.res));
    } else if (IS(mongoc_bulkwriteresult_matchedcount)) {
        BSON_APPEND_INT64(out, "value", mongoc_bulkwriteresult_matchedcount(reply.res));
    } else if (IS(mongoc_bulkwriteresult_modifiedcount)) {
        BSON_APPEND_INT64(out, "value", mongoc_bulkwriteresult_modifiedcount(reply.res));
    } else if (IS(mongoc_bulkwriteresult_deletedcount)) {
        BSON_APPEND_INT64(out, "value", mongoc_bulkwriteresult_deletedcount(reply.res));
    } else if (IS(mongoc_bulkwriteresult_serverid)) {
        BSON_APPEND_INT64(out, "value", (int64_t) mongoc_bulkwriteresult_serverid(reply.res));
    } else if (IS(mongoc_bulkwriteresult_insertresults)) {
        nullable_document(out, mongoc_bulkwriteresult_insertresults(reply.res));
    } else if (IS(mongoc_bulkwriteresult_updateresults)) {
        nullable_document(out, mongoc_bulkwriteresult_updateresults(reply.res));
    } else if (IS(mongoc_bulkwriteresult_deleteresults)) {
        nullable_document(out, mongoc_bulkwriteresult_deleteresults(reply.res));
    } else if (IS(mongoc_bulkwriteexception_error)) {
        bson_error_t err = {0};
        bool failed = mongoc_bulkwriteexception_error(reply.exc, &err);
        BSON_APPEND_BOOL(out, "failed", failed);
        if (failed) describe_error(out, &err);
    } else if (IS(mongoc_bulkwriteexception_writeerrors)) {
        nullable_document(out, mongoc_bulkwriteexception_writeerrors(reply.exc));
    } else if (IS(mongoc_bulkwriteexception_writeconcernerrors)) {
        nullable_document(out, mongoc_bulkwriteexception_writeconcernerrors(reply.exc));
    } else if (IS(mongoc_bulkwriteexception_errorreply)) {
        nullable_document(out, mongoc_bulkwriteexception_errorreply(reply.exc));
    } else {
        exit(2);
    }
}

/* Each registered program owns at most one object of each option type. */
#define OPTIONS(type, slot)                                                  \
    if (IS(type##_new)) {                                                    \
        if (h->slot) exit(2);                                                \
        h->slot = type##_new();                                              \
        BSON_APPEND_BOOL(out, "created", h->slot != NULL);                    \
        return;                                                              \
    }                                                                        \
    if (IS(type##_destroy)) {                                                \
        if (!h->slot) exit(2);                                               \
        type##_destroy(h->slot);                                             \
        h->slot = NULL;                                                      \
        return;                                                              \
    }

void invoke_bulk_handle(mongoc_client_t *client, mongoc_client_session_t *session, uint32_t selected,
                        bulk_handles_t *h, const bson_t *req, bson_t *out) {
    const char *api = text(req, "api");
    OPTIONS(mongoc_bulkwriteopts, opts)
    OPTIONS(mongoc_bulkwrite_insertoneopts, insertone)
    OPTIONS(mongoc_bulkwrite_updateoneopts, updateone)
    OPTIONS(mongoc_bulkwrite_updatemanyopts, updatemany)
    OPTIONS(mongoc_bulkwrite_replaceoneopts, replaceone)
    OPTIONS(mongoc_bulkwrite_deleteoneopts, deleteone)
    OPTIONS(mongoc_bulkwrite_deletemanyopts, deletemany)

    bson_error_t err = {0};
    if (IS(mongoc_client_bulkwrite_new) || IS(mongoc_bulkwrite_new)) {
        if (bulk_handles_open(h)) exit(2);
        h->bulk = IS(mongoc_client_bulkwrite_new) ? mongoc_client_bulkwrite_new(client) : mongoc_bulkwrite_new();
        BSON_APPEND_BOOL(out, "created", h->bulk != NULL);
    } else if (IS(mongoc_bulkwrite_set_client)) {
        mongoc_bulkwrite_set_client(h->bulk, client);
    } else if (IS(mongoc_bulkwrite_set_session)) {
        if (!session) exit(2);
        mongoc_bulkwrite_set_session(h->bulk, session);
    } else if (strstr(api, "opts_set_")) {
        set_option(h, api, selected, req);
    } else if (strstr(api, "_append_")) {
        append(h, api, req, out);
    } else if (IS(mongoc_bulkwrite_execute)) {
        h->reply = mongoc_bulkwrite_execute(h->bulk, h->opts);
        BSON_APPEND_BOOL(out, "hasResult", h->reply.res != NULL);
        BSON_APPEND_BOOL(out, "hasException", h->reply.exc != NULL);
    } else if (IS(mongoc_bulkwrite_check_acknowledged)) {
        mongoc_bulkwrite_check_acknowledged_t ack = mongoc_bulkwrite_check_acknowledged(h->bulk, &err);
        BSON_APPEND_BOOL(out, "ok", ack.is_ok);
        if (ack.is_ok) BSON_APPEND_BOOL(out, "value", ack.is_acknowledged);
        else describe_error(out, &err);
    } else if (IS(mongoc_bulkwrite_serverid)) {
        mongoc_bulkwrite_serverid_t id = mongoc_bulkwrite_serverid(h->bulk, &err);
        BSON_APPEND_BOOL(out, "ok", id.is_ok);
        if (id.is_ok) BSON_APPEND_INT64(out, "value", (int64_t) id.serverid);
        else describe_error(out, &err);
    } else if (IS(mongoc_bulkwrite_destroy)) {
        mongoc_bulkwrite_destroy(h->bulk);
        h->bulk = NULL;
    } else if (IS(mongoc_bulkwriteresult_destroy)) {
        mongoc_bulkwriteresult_destroy(h->reply.res);
        h->reply.res = NULL;
    } else if (IS(mongoc_bulkwriteexception_destroy)) {
        mongoc_bulkwriteexception_destroy(h->reply.exc);
        h->reply.exc = NULL;
    } else {
        observe(h->reply, api, out);
    }
}
