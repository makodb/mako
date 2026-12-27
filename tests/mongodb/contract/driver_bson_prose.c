/* libbson corpus prose tests. Never normalize duplicate keys through a map. */
#include "driver.h"

#include <limits.h>
#include <string.h>
#include <unistd.h>

typedef struct {
    bson_t parent;
    bson_t child;
    bool nested;
    bson_t *owner;
    bson_iter_t cursor;
} prose_state_t;

static bool result(bson_t *value, bool accepted, const bson_t *doc) {
    return BSON_APPEND_BOOL(value, "accepted", accepted)
        && BSON_APPEND_BINARY(value, "document", BSON_SUBTYPE_BINARY, bson_get_data(doc), doc->len);
}

static bool input_document(const bson_t *req, bson_t *doc) {
    bson_iter_t field;
    if (!bson_iter_init_find(&field, req, "source") || !BSON_ITER_HOLDS_BINARY(&field)) return false;
    uint32_t n;
    bson_subtype_t type;
    const uint8_t *bytes;
    bson_iter_binary(&field, &type, &n, &bytes);
    return type == BSON_SUBTYPE_BINARY && bson_init_static(doc, bytes, n);
}

static bool utf8(const bson_t *req, const char *key, const char **str, int *length) {
    bson_iter_t field;
    if (!bson_iter_init_find(&field, req, key) || !BSON_ITER_HOLDS_UTF8(&field)) return false;
    uint32_t n;
    *str = bson_iter_utf8(&field, &n);
    if (n > INT_MAX) return false;
    *length = (int)n;
    return true;
}

static bool iterate(prose_state_t *s, const bson_t *req, bson_t *reply) {
    if (bson_has_field(req, "source")) {
        bson_t doc;
        if (s->owner || !input_document(req, &doc)) return false;
        s->owner = bson_copy(&doc);
        if (!bson_iter_init(&s->cursor, s->owner)) return false;
    }
    if (!s->owner) return false;
    if (!bson_iter_next(&s->cursor)) return BSON_APPEND_BOOL(reply, "value", false);
    if (!BSON_ITER_HOLDS_INT32(&s->cursor)) return false;
    bson_t value = BSON_INITIALIZER;
    bool ok = BSON_APPEND_UTF8(&value, "key", bson_iter_key(&s->cursor))
        && BSON_APPEND_INT32(&value, "number", bson_iter_int32(&s->cursor))
        && BSON_APPEND_DOCUMENT(reply, "value", &value);
    bson_destroy(&value);
    return ok;
}

static bool lookup(const bson_t *req, const char *api, const bson_t *doc, bson_t *reply) {
    const char *key = text(req, "key");
    bson_iter_t it, descendant;
    if (!bson_iter_init(&it, doc)) return false;
    bool found;
    if (!strcmp(api, "bson_iter_find")) found = bson_iter_find(&it, key);
    else if (!strcmp(api, "bson_iter_find_case")) found = bson_iter_find_case(&it, key);
    else if (!strcmp(api, "bson_iter_find_w_len")) found = bson_iter_find_w_len(&it, key, (int)strlen(key));
    else if (!strcmp(api, "bson_iter_find_descendant")) {
        found = bson_iter_find_descendant(&it, key, &descendant);
        if (found) it = descendant;
    } else return false;
    return found && BSON_ITER_HOLDS_INT32(&it) && BSON_APPEND_INT32(reply, "value", bson_iter_int32(&it));
}

static bool build(prose_state_t *s, const bson_t *req, const char *api, bson_t *out) {
    const char *str;
    int len;
    bson_iter_t it;
    if (!strcmp(api, "bson_append_binary")) {
        if (!bson_iter_init_find(&it, req, "legacy") || !BSON_ITER_HOLDS_BOOL(&it)) return false;
        bson_subtype_t type = bson_iter_bool(&it) ? BSON_SUBTYPE_UUID_DEPRECATED : BSON_SUBTYPE_UUID;
        if (!bson_iter_init_find(&it, req, "payload") || !BSON_ITER_HOLDS_BINARY(&it)) return false;
        uint32_t n;
        bson_subtype_t payload;
        const uint8_t *bytes;
        bson_iter_binary(&it, &payload, &n, &bytes);
        if (n != 16 || payload != BSON_SUBTYPE_BINARY) return false;
        bool appended = bson_append_binary(&s->parent, "v", 1, type, bytes, n);
        return result(out, appended, &s->parent);
    }
    if (!strcmp(api, "bson_append_int32")) {
        if (!utf8(req, "key", &str, &len)
            || !bson_iter_init_find(&it, req, "number") || !BSON_ITER_HOLDS_INT32(&it)) return false;
        bson_t *target = s->nested ? &s->child : &s->parent;
        bool appended = bson_append_int32(target, str, len, bson_iter_int32(&it));
        return result(out, appended, target);
    }
    if (!strcmp(api, "bson_append_document_end")) {
        if (!s->nested) return false;
        bool ended = bson_append_document_end(&s->parent, &s->child);
        s->nested = false;
        return result(out, ended, &s->parent);
    }
    if (!strcmp(api, "bson_append_regex_w_len")) {
        if (!utf8(req, "pattern", &str, &len)) return false;
        bool appended = bson_append_regex_w_len(&s->parent, "r", -1, str, len, text(req, "options"));
        return result(out, appended, &s->parent);
    }
    if (!strcmp(api, "bson_init_from_json")) {
        bson_t parsed;
        bson_error_t err = {0};
        if (!utf8(req, "json", &str, &len)) return false;
        if (!bson_init_from_json(&parsed, str, len, &err)) {
            return BSON_APPEND_BOOL(out, "accepted", false) && BSON_APPEND_UTF8(out, "message", err.message);
        }
        bool ok = result(out, true, &parsed);
        bson_destroy(&parsed);
        return ok;
    }
    bson_t doc;
    if (!input_document(req, &doc)) return false;
    if (!strcmp(api, "bson_iter_binary")) {
        if (!bson_iter_init_find(&it, &doc, "v") || !BSON_ITER_HOLDS_BINARY(&it)) return false;
        uint32_t n;
        bson_subtype_t subtype;
        const uint8_t *bytes;
        bson_iter_binary(&it, &subtype, &n, &bytes);
        return BSON_APPEND_INT32(out, "subtype", (int32_t)subtype)
            && BSON_APPEND_BINARY(out, "payload", BSON_SUBTYPE_BINARY, bytes, n);
    }
    if (!strcmp(api, "bson_append_iter")) {
        if (!bson_iter_init_find(&it, req, "position") || !BSON_ITER_HOLDS_INT32(&it)) return false;
        int32_t n = bson_iter_int32(&it);
        if (n < 0 || n > 1 || !bson_iter_init(&it, &doc)) return false;
        for (int32_t j = 0; j <= n; ++j) if (!bson_iter_next(&it)) return false;
        bool appended = bson_append_iter(&s->parent, NULL, -1, &it);
        return result(out, appended, &s->parent);
    }
    if (!strcmp(api, "bson_validate_with_error_and_offset")) {
        if (!bson_iter_init_find(&it, req, "flags") || !BSON_ITER_HOLDS_INT32(&it)) return false;
        bson_error_t err = {0};
        size_t offset = SIZE_MAX;
        bool valid = bson_validate_with_error_and_offset(&doc, (bson_validate_flags_t)bson_iter_int32(&it),
                                                         &offset, &err);
        return BSON_APPEND_BOOL(out, "accepted", valid)
            && BSON_APPEND_INT32(out, "code", (int32_t)err.code)
            && BSON_APPEND_UTF8(out, "message", err.message)
            && (valid || (offset <= INT32_MAX && BSON_APPEND_INT32(out, "offset", (int32_t)offset)
                          && BSON_APPEND_BOOL(out, "invalid", err.domain == BSON_ERROR_INVALID)));
    }
    if (!strcmp(api, "bson_validate_with_error")) {
        if (!bson_iter_init_find(&it, req, "flags") || !BSON_ITER_HOLDS_INT32(&it)) return false;
        bson_error_t err = {0};
        bool valid = bson_validate_with_error(&doc, (bson_validate_flags_t)bson_iter_int32(&it), &err);
        return BSON_APPEND_BOOL(out, "accepted", valid)
            && (valid || (BSON_APPEND_BOOL(out, "invalid", err.domain == BSON_ERROR_INVALID)
                          && BSON_APPEND_INT32(out, "code", (int32_t)err.code)
                          && BSON_APPEND_UTF8(out, "message", err.message)));
    }
    return false;
}

static bool observe(prose_state_t *s, const bson_t *req, bson_t *reply) {
    const char *api = text(req, "api");
    if (!strcmp(api, "bson_decimal128_to_string")) {
        bson_iter_t it;
        bson_decimal128_t number;
        if (!bson_iter_init_find(&it, req, "number") || !bson_iter_decimal128(&it, &number)) return false;
        char out[BSON_DECIMAL128_STRING];
        bson_decimal128_to_string(&number, out);
        return BSON_APPEND_UTF8(reply, "value", out);
    }
    if (!strcmp(api, "bson_decimal128_from_string") || !strcmp(api, "bson_decimal128_from_string_w_len")) {
        bson_decimal128_t number = {0};
        const char *input;
        int length;
        if (!utf8(req, "text", &input, &length) || strlen(input) != (size_t)length) return false;
        bool accepted;
        if (!strcmp(api, "bson_decimal128_from_string")) {
            accepted = bson_decimal128_from_string(input, &number);
        } else {
            bson_iter_t it;
            if (!bson_iter_init_find(&it, req, "size") || !BSON_ITER_HOLDS_INT32(&it)) return false;
            int32_t size = bson_iter_int32(&it);
            if (size < -1 || size > length) return false;
            accepted = bson_decimal128_from_string_w_len(input, size, &number);
        }
        bson_t value;
        return BSON_APPEND_DOCUMENT_BEGIN(reply, "value", &value)
            && BSON_APPEND_BOOL(&value, "accepted", accepted)
            && BSON_APPEND_DECIMAL128(&value, "number", &number)
            && bson_append_document_end(reply, &value);
    }
    if (!strcmp(api, "bson_append_document_begin")) {
        if (s->nested) return false;
        s->nested = bson_append_document_begin(&s->parent, text(req, "key"), -1, &s->child);
        return BSON_APPEND_BOOL(reply, "value", s->nested);
    }
    if (!strcmp(api, "bson_iter_next")) return iterate(s, req, reply);
    bson_t doc;
    if (strstr(api, "bson_iter_find") == api)
        return input_document(req, &doc) && lookup(req, api, &doc, reply);
    bool canonical = !strcmp(api, "bson_as_canonical_extended_json");
    if (canonical || !strcmp(api, "bson_as_relaxed_extended_json")) {
        if (!input_document(req, &doc)) return false;
        char *json = canonical ? bson_as_canonical_extended_json(&doc, NULL)
                               : bson_as_relaxed_extended_json(&doc, NULL);
        bool ok = json && BSON_APPEND_UTF8(reply, "value", json);
        bson_free(json);
        return ok;
    }
    bson_t out = BSON_INITIALIZER;
    bool ok = build(s, req, api, &out) && BSON_APPEND_DOCUMENT(reply, "value", &out);
    bson_destroy(&out);
    return ok;
}

int driver_bson_prose_main(void) {
    bson_reader_t *reader = bson_reader_new_from_fd(STDIN_FILENO, false);
    const bson_t *request;
    bool eof = false, ok = true, seen = false;
    prose_state_t s = {0};
    bson_init(&s.parent);
    while (ok && (request = bson_reader_read(reader, &eof))) {
        bson_t reply = BSON_INITIALIZER;
        bson_t empty = BSON_INITIALIZER;
        seen = true;
        ok = observe(&s, request, &reply) && BSON_APPEND_BOOL(&reply, "returned", true)
            && BSON_APPEND_ARRAY(&reply, "events", &empty)
            && fwrite(bson_get_data(&reply), 1, reply.len, stdout) == reply.len;
        bson_destroy(&reply);
        bson_destroy(&empty);
    }
    if (s.owner) bson_destroy(s.owner);
    if (s.nested) {
        bson_append_document_end(&s.parent, &s.child);
        ok = false;
    }
    bson_destroy(&s.parent);
    bson_reader_destroy(reader);
    return ok && eof && seen && !fflush(stdout) ? 0 : 2;
}
