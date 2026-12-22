/* Run the library lifetime in a private process without creating a client. */
#include "driver.h"
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

static int component(const bson_t *request, const char *key) {
    bson_iter_t it;
    if (!bson_iter_init_find(&it, request, key) || !BSON_ITER_HOLDS_INT32(&it) || bson_iter_int32(&it) < 0) {
        exit(2);
    }
    return bson_iter_int32(&it);
}

static bool query(const char *api, const bson_t *request, bson_t *result) {
    if (!strcmp(api, "mongoc_get_version")) {
        return BSON_APPEND_UTF8(result, "value", mongoc_get_version());
    }
    if (!strcmp(api, "mongoc_get_major_version")) {
        return BSON_APPEND_INT32(result, "value", mongoc_get_major_version());
    }
    if (!strcmp(api, "mongoc_get_minor_version")) {
        return BSON_APPEND_INT32(result, "value", mongoc_get_minor_version());
    }
    if (!strcmp(api, "mongoc_get_micro_version")) {
        return BSON_APPEND_INT32(result, "value", mongoc_get_micro_version());
    }
    if (!strcmp(api, "mongoc_check_version")) {
        bool ok = mongoc_check_version(component(request, "major"), component(request, "minor"),
                                       component(request, "micro"));
        return BSON_APPEND_BOOL(result, "value", ok);
    }
    return false;
}

int driver_runtime_main(void) {
    enum {NEW, ACTIVE, CLOSED} state = NEW;
    bson_reader_t *reader = bson_reader_new_from_fd(STDIN_FILENO, false);
    bool eof = false, ok = true;
    const bson_t *request;
    while (ok && (request = bson_reader_read(reader, &eof))) {
        bson_t result = BSON_INITIALIZER;
        bson_t empty = BSON_INITIALIZER;
        const char *api = text(request, "api");
        if (state == NEW && !strcmp(api, "mongoc_init")) {
            mongoc_init();
            state = ACTIVE;
        } else if (state == ACTIVE && !strcmp(api, "mongoc_cleanup")) {
            mongoc_cleanup();
            state = CLOSED;
        } else {
            ok = state == ACTIVE && query(api, request, &result);
        }
        ok = ok && BSON_APPEND_BOOL(&result, "returned", true) &&
             BSON_APPEND_ARRAY(&result, "events", &empty) &&
             fwrite(bson_get_data(&result), 1, result.len, stdout) == result.len;
        bson_destroy(&empty);
        bson_destroy(&result);
    }
    if (state == ACTIVE) mongoc_cleanup();
    bson_reader_destroy(reader);
    return ok && eof && state == CLOSED && !fflush(stdout) ? 0 : 2;
}
