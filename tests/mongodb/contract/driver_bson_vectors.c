/* Typed libbson vector calls on local documents. Keep view backing storage alive. */
#include "driver.h"

#include <string.h>
#include <unistd.h>

typedef enum { NONE, SIGNED_BYTE, FLOAT, PACKED } kind_t;

typedef struct {
    bson_t *owner;
    kind_t current;
    bson_vector_int8_const_view_t bytes;
    bson_vector_float32_const_view_t floats;
    bson_vector_packed_bit_const_view_t bits;
    bson_t destination;
    bson_vector_packed_bit_view_t write;
    size_t capacity;
    bool initialized;
} vector_state_t;

static bool from_array(const char *api, const bson_t *req, bson_t *out) {
    bson_iter_t field, items;
    if (!bson_iter_init_find(&field, req, "items") || !BSON_ITER_HOLDS_ARRAY(&field)
        || !bson_iter_recurse(&field, &items)) return false;
    bson_error_t err = {0};
    bson_t dest = BSON_INITIALIZER;
    bool accepted;
    if (!strcmp(api, "bson_append_vector_int8_from_array"))
        accepted = bson_append_vector_int8_from_array(&dest, "vector", -1, &items, &err);
    else if (!strcmp(api, "bson_append_vector_float32_from_array"))
        accepted = bson_append_vector_float32_from_array(&dest, "vector", -1, &items, &err);
    else if (!strcmp(api, "bson_append_vector_packed_bit_from_array"))
        accepted = bson_append_vector_packed_bit_from_array(&dest, "vector", -1, &items, &err);
    else {
        bson_destroy(&dest);
        return false;
    }
    bool ok = BSON_APPEND_BOOL(out, "accepted", accepted)
        && BSON_APPEND_BINARY(out, "document", BSON_SUBTYPE_BINARY, bson_get_data(&dest), dest.len);
    if (!accepted)
        ok = ok && BSON_APPEND_BOOL(out, "vectorError", err.domain == BSON_ERROR_VECTOR)
            && BSON_APPEND_INT32(out, "code", (int32_t)err.code)
            && BSON_APPEND_UTF8(out, "message", err.message);
    bson_destroy(&dest);
    return ok;
}

static bool view(vector_state_t *s, const char *api, const bson_t *req, bson_t *reply) {
    if (s->owner) bson_destroy(s->owner);
    s->owner = bson_copy(req);
    s->current = NONE;
    bson_iter_t field;
    if (!bson_iter_init_find(&field, s->owner, "vector")) return false;
    if (!strcmp(api, "bson_vector_int8_const_view_from_iter")) {
        if (bson_vector_int8_const_view_from_iter(&s->bytes, &field)) s->current = SIGNED_BYTE;
    } else if (!strcmp(api, "bson_vector_float32_const_view_from_iter")) {
        if (bson_vector_float32_const_view_from_iter(&s->floats, &field)) s->current = FLOAT;
    } else if (!strcmp(api, "bson_vector_packed_bit_const_view_from_iter")) {
        if (bson_vector_packed_bit_const_view_from_iter(&s->bits, &field)) s->current = PACKED;
    } else return false;
    return BSON_APPEND_BOOL(reply, "value", s->current != NONE);
}

static bool packed_write(vector_state_t *s, const bson_t *req, bson_t *out) {
    bson_iter_t field;
    if (!s->capacity || !bson_iter_init_find(&field, req, "offset") || !BSON_ITER_HOLDS_INT32(&field)) return false;
    int32_t off = bson_iter_int32(&field);
    if (off < 0 || !bson_iter_init_find(&field, req, "data") || !BSON_ITER_HOLDS_BINARY(&field)) return false;
    uint32_t len;
    bson_subtype_t subtype;
    const uint8_t *data;
    bson_iter_binary(&field, &subtype, &len, &data);
    if (subtype != BSON_SUBTYPE_BINARY || (!s->initialized && (off || len != s->capacity))) return false;
    bool accepted = bson_vector_packed_bit_view_write_packed(s->write, data, len, (size_t)off);
    if (accepted) s->initialized = true;
    return s->initialized && BSON_APPEND_BOOL(out, "accepted", accepted)
        && bson_concat(out, &s->destination);
}

static bool observe(vector_state_t *s, const bson_t *req, bson_t *reply) {
    const char *api = text(req, "api");
    if (strstr(api, "_const_view_from_iter")) return view(s, api, req, reply);
    if (!strcmp(api, "bson_append_vector_packed_bit_uninit")) {
        bson_iter_t field;
        if (!bson_iter_init_find(&field, req, "bits") || !BSON_ITER_HOLDS_INT32(&field)) return false;
        int32_t bits = bson_iter_int32(&field);
        if (bits < 1 || bits > 16 || s->capacity) return false;
        bool ok = bson_append_vector_packed_bit_uninit(&s->destination, "vector", -1, (size_t)bits, &s->write);
        if (ok) s->capacity = ((size_t)bits + 7) / 8;
        return BSON_APPEND_BOOL(reply, "value", ok);
    }
    bson_t out = BSON_INITIALIZER;
    bool ok = false;
    if (strstr(api, "_from_array")) ok = from_array(api, req, &out);
    else if (!strcmp(api, "bson_vector_packed_bit_view_write_packed")) ok = packed_write(s, req, &out);
    else if (s->current == SIGNED_BYTE && !strcmp(api, "bson_append_array_from_vector_int8"))
        ok = bson_append_array_from_vector_int8(&out, "items", -1, s->bytes);
    else if (s->current == FLOAT && !strcmp(api, "bson_append_array_from_vector_float32"))
        ok = bson_append_array_from_vector_float32(&out, "items", -1, s->floats);
    else if (s->current == PACKED && !strcmp(api, "bson_append_array_from_vector_packed_bit"))
        ok = bson_append_array_from_vector_packed_bit(&out, "items", -1, s->bits);
    ok = ok && BSON_APPEND_DOCUMENT(reply, "value", &out);
    bson_destroy(&out);
    return ok;
}

int driver_bson_vectors_main(void) {
    bson_reader_t *reader = bson_reader_new_from_fd(STDIN_FILENO, false);
    const bson_t *request;
    bool eof = false, ok = true, seen = false;
    vector_state_t s = {0};
    bson_init(&s.destination);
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
    bson_destroy(&s.destination);
    bson_reader_destroy(reader);
    return ok && eof && seen && !fflush(stdout) ? 0 : 2;
}
