/* Typed URI access. Report actual storage widths and return values. */
#include "driver.h"

#include <stdlib.h>
#include <string.h>

static bson_iter_t field(const bson_t *doc, const char *key, bson_type_t type) {
    bson_iter_t it;
    if (!bson_iter_init_find(&it, doc, key) || bson_iter_type(&it) != type) exit(2);
    return it;
}

static bool classify(const char *api, const char *key) {
    if (!strcmp(api, "mongoc_uri_option_is_bool")) return mongoc_uri_option_is_bool(key);
    if (!strcmp(api, "mongoc_uri_option_is_utf8")) return mongoc_uri_option_is_utf8(key);
    if (!strcmp(api, "mongoc_uri_option_is_int64")) return mongoc_uri_option_is_int64(key);
    if (!strcmp(api, "mongoc_uri_option_is_int32")) return mongoc_uri_option_is_int32(key);
    exit(2);
}

bool driver_uri_option(mongoc_uri_t *uri, const bson_t *req, bson_t *out) {
    const char *api = text(req, "api");
    const char *key = text(req, "option");
    if (!strncmp(api, "mongoc_uri_option_is_", sizeof "mongoc_uri_option_is_" - 1)) {
        return BSON_APPEND_BOOL(out, "value", classify(api, key));
    }
    if (!uri) return false;
    if (!strcmp(api, "mongoc_uri_has_option")) {
        return BSON_APPEND_BOOL(out, "value", mongoc_uri_has_option(uri, key));
    }
    if (!strcmp(api, "mongoc_uri_set_option_as_int32")) {
        bson_iter_t it = field(req, "value", BSON_TYPE_INT32);
        return mongoc_uri_set_option_as_int32(uri, key, bson_iter_int32(&it));
    }
    if (!strcmp(api, "mongoc_uri_set_option_as_int64")) {
        bson_iter_t it = field(req, "value", BSON_TYPE_INT64);
        return mongoc_uri_set_option_as_int64(uri, key, bson_iter_int64(&it));
    }
    if (!strcmp(api, "mongoc_uri_set_option_as_bool")) {
        bson_iter_t it = field(req, "value", BSON_TYPE_BOOL);
        return mongoc_uri_set_option_as_bool(uri, key, bson_iter_bool(&it));
    }
    if (!strcmp(api, "mongoc_uri_set_option_as_utf8")) {
        return mongoc_uri_set_option_as_utf8(uri, key, text(req, "value"));
    }
    if (!strcmp(api, "mongoc_uri_get_option_as_int32")) {
        bson_iter_t it = field(req, "fallback", BSON_TYPE_INT32);
        return BSON_APPEND_INT32(out, "value", mongoc_uri_get_option_as_int32(uri, key, bson_iter_int32(&it)));
    }
    if (!strcmp(api, "mongoc_uri_get_option_as_int64")) {
        bson_iter_t it = field(req, "fallback", BSON_TYPE_INT64);
        return BSON_APPEND_INT64(out, "value", mongoc_uri_get_option_as_int64(uri, key, bson_iter_int64(&it)));
    }
    if (!strcmp(api, "mongoc_uri_get_option_as_bool")) {
        bson_iter_t it = field(req, "fallback", BSON_TYPE_BOOL);
        return BSON_APPEND_BOOL(out, "value", mongoc_uri_get_option_as_bool(uri, key, bson_iter_bool(&it)));
    }
    if (!strcmp(api, "mongoc_uri_get_option_as_utf8")) {
        const char *value = mongoc_uri_get_option_as_utf8(uri, key, text(req, "fallback"));
        return value ? BSON_APPEND_UTF8(out, "value", value) : BSON_APPEND_NULL(out, "value");
    }
    exit(2);
}
