/* Each request holds one published BSON corpus input. All JSON is returned verbatim. */
#include "driver.h"

#include <string.h>
#include <unistd.h>

static bool render(const bson_t *source, bool canonical, bson_t *value) {
    size_t length = 0;
    char *json = canonical ? bson_as_canonical_extended_json(source, &length)
                           : bson_as_relaxed_extended_json(source, &length);
    if (!json) return BSON_APPEND_NULL(value, "json");
    bool ok = length <= INT32_MAX && bson_append_utf8(value, "json", -1, json, (int)length);
    bson_free(json);
    return ok;
}

static bool observe(const bson_t *req, bson_t *value) {
    const char *api = text(req, "api");
    bson_iter_t it;
    if (!strcmp(api, "bson_decimal128_from_string")) {
        bson_decimal128_t dec = {0};
        bool accepted = bson_decimal128_from_string(text(req, "decimal"), &dec);
        return BSON_APPEND_BOOL(value, "accepted", accepted)
            && BSON_APPEND_BOOL(value, "nan", dec.high == UINT64_C(0x7c00000000000000));
    }
    if (!strcmp(api, "bson_new_from_json")) {
        if (!bson_iter_init_find(&it, req, "json") || !BSON_ITER_HOLDS_UTF8(&it)) return false;
        uint32_t len;
        const char *str = bson_iter_utf8(&it, &len);
        bson_error_t error = {0};
        bson_t *doc = bson_new_from_json((const uint8_t *)str, (ssize_t)len, &error);
        bool ok = BSON_APPEND_BOOL(value, "accepted", doc != NULL);
        if (doc) {
            if (bson_iter_init_find(&it, req, "compare") && bson_iter_bool(&it))
                ok = ok && BSON_APPEND_BINARY(value, "bson", BSON_SUBTYPE_BINARY, bson_get_data(doc), doc->len);
            if (bson_iter_init_find(&it, req, "canonical") && bson_iter_bool(&it))
                ok = ok && render(doc, true, value);
            if (bson_iter_init_find(&it, req, "relaxed") && bson_iter_bool(&it))
                ok = ok && render(doc, false, value);
            bson_destroy(doc);
        }
        return ok;
    }
    if (!bson_iter_init_find(&it, req, "bson") || !BSON_ITER_HOLDS_BINARY(&it)) return false;
    bson_subtype_t subtype;
    const uint8_t *data;
    uint32_t size;
    bson_iter_binary(&it, &subtype, &size, &data);
    if (subtype != BSON_SUBTYPE_BINARY) return false;
    bson_t doc;
    bool opened = bson_init_static(&doc, data, size);
    if (!strcmp(api, "bson_init_static")) {
        /* Follow test-bson-corpus.c's three alternatives for a decoding error. */
        char *json = opened && !bson_empty(&doc) ? bson_as_canonical_extended_json(&doc, NULL) : NULL;
        bool ok = BSON_APPEND_BOOL(value, "rejected", json == NULL);
        bson_free(json);
        return ok;
    }
    if (!opened) return BSON_APPEND_NULL(value, "json");
    if (!strcmp(api, "bson_as_canonical_extended_json")) return render(&doc, true, value);
    if (!strcmp(api, "bson_as_relaxed_extended_json")) return render(&doc, false, value);
    return false;
}

int driver_bson_corpus_main(void) {
    bson_reader_t *reader = bson_reader_new_from_fd(STDIN_FILENO, false);
    bool eof = false;
    const bson_t *req = bson_reader_read(reader, &eof);
    bson_t value = BSON_INITIALIZER;
    bson_t reply = BSON_INITIALIZER;
    bson_t empty = BSON_INITIALIZER;
    bool ok = req && observe(req, &value)
        && !bson_reader_read(reader, &eof) && eof
        && BSON_APPEND_DOCUMENT(&reply, "value", &value)
        && BSON_APPEND_BOOL(&reply, "returned", true) && BSON_APPEND_ARRAY(&reply, "events", &empty)
        && fwrite(bson_get_data(&reply), 1, reply.len, stdout) == reply.len;
    bson_destroy(&value);
    bson_destroy(&reply);
    bson_destroy(&empty);
    bson_reader_destroy(reader);
    return ok && !fflush(stdout) ? 0 : 2;
}
