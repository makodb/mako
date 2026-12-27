/* Exercise the public findAndModify builder with independent caller storage. */
#include "driver.h"
#include <stdlib.h>
#include <string.h>

static bool set_document(const char *action, mongoc_find_and_modify_opts_t *opts, const bson_t *req) {
    bson_iter_t it;
    if (!bson_iter_init_find(&it, req, "input")) {
        exit(2);
    }
    bson_t *input = NULL;
    if (BSON_ITER_HOLDS_DOCUMENT(&it)) {
        bson_t view;
        subdoc(req, "input", &view);
        input = bson_copy(&view);
        bson_destroy(&view);
    } else if (!BSON_ITER_HOLDS_NULL(&it)) {
        exit(2);
    }
    bool ok;
    if (!strcmp(action, "set_sort")) {
        ok = mongoc_find_and_modify_opts_set_sort(opts, input);
    } else if (!strcmp(action, "set_fields")) {
        ok = mongoc_find_and_modify_opts_set_fields(opts, input);
    } else if (!strcmp(action, "set_update")) {
        ok = mongoc_find_and_modify_opts_set_update(opts, input);
    } else if (!strcmp(action, "append")) {
        ok = mongoc_find_and_modify_opts_append(opts, input);
    } else {
        exit(2);
    }
    if (input) {
        BSON_APPEND_BOOL(input, "afterSet", true);
        bson_destroy(input);
    }
    return ok;
}

static void get_document(const char *action, const mongoc_find_and_modify_opts_t *opts, bson_t *out) {
    bson_t result;
    if (!strcmp(action, "get_sort")) {
        mongoc_find_and_modify_opts_get_sort(opts, &result);
    } else if (!strcmp(action, "get_fields")) {
        mongoc_find_and_modify_opts_get_fields(opts, &result);
    } else if (!strcmp(action, "get_update")) {
        mongoc_find_and_modify_opts_get_update(opts, &result);
    } else if (!strcmp(action, "get_extra")) {
        mongoc_find_and_modify_opts_get_extra(opts, &result);
    } else {
        exit(2);
    }
    BSON_APPEND_DOCUMENT(out, "value", &result);
    BSON_APPEND_BOOL(&result, "afterGet", true);
    bson_destroy(&result);
}

bool observe_modify(const char *action, settings_slot_t *slot, const bson_t *req, bson_t *out) {
    mongoc_find_and_modify_opts_t *opts = slot->modify;
    bson_iter_t it;
    bool input = bson_iter_init_find(&it, req, "input");
    if (!strcmp(action, "new") && !opts) {
        slot->modify = mongoc_find_and_modify_opts_new();
        return slot->modify != NULL;
    } else if (!opts) {
        exit(2);
    } else if (!strcmp(action, "destroy")) {
        mongoc_find_and_modify_opts_destroy(opts);
        slot->modify = NULL;
    } else if (!strcmp(action, "get_flags")) {
        BSON_APPEND_INT32(out, "value", mongoc_find_and_modify_opts_get_flags(opts));
    } else if (!strcmp(action, "get_bypass_document_validation")) {
        BSON_APPEND_BOOL(out, "value", mongoc_find_and_modify_opts_get_bypass_document_validation(opts));
    } else if (!strcmp(action, "get_max_time_ms")) {
        BSON_APPEND_INT64(out, "value", mongoc_find_and_modify_opts_get_max_time_ms(opts));
    } else if (!strcmp(action, "set_flags") && input && BSON_ITER_HOLDS_INT32(&it)) {
        return mongoc_find_and_modify_opts_set_flags(opts, (mongoc_find_and_modify_flags_t) bson_iter_int32(&it));
    } else if (!strcmp(action, "set_bypass_document_validation") && input && BSON_ITER_HOLDS_BOOL(&it)) {
        return mongoc_find_and_modify_opts_set_bypass_document_validation(opts, bson_iter_bool(&it));
    } else if (!strcmp(action, "set_max_time_ms") && input && BSON_ITER_HOLDS_INT64(&it) &&
               bson_iter_int64(&it) >= 0 && bson_iter_int64(&it) <= UINT32_MAX) {
        return mongoc_find_and_modify_opts_set_max_time_ms(opts, (uint32_t) bson_iter_int64(&it));
    } else if (!strncmp(action, "get_", 4)) {
        get_document(action, opts, out);
    } else {
        return set_document(action, opts, req);
    }
    return true;
}
