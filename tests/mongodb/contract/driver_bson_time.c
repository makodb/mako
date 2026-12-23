/* Local public libbson calls. No connection, command, clock or timezone is involved. */
#include "driver.h"

#include <string.h>
#include <unistd.h>

typedef struct {
    bson_oid_t oid;
    bool has_oid;
    bson_t date;
    bool has_date;
} time_state_t;

static bool observe(time_state_t *s, const bson_t *req, bson_t *reply) {
    const char *api = text(req, "api");
    bson_iter_t arg;
    if (!strcmp(api, "bson_oid_is_valid")) {
        const char *str = text(req, "text");
        if (!bson_iter_init_find(&arg, req, "length") || !BSON_ITER_HOLDS_INT32(&arg)) return false;
        int32_t n = bson_iter_int32(&arg);
        if (n < 0 || (size_t)n > strlen(str) + 1) return false;
        return BSON_APPEND_BOOL(reply, "value", bson_oid_is_valid(str, (size_t)n));
    }
    if (!strcmp(api, "bson_oid_init_from_string")) {
        const char *str = text(req, "text");
        if (strlen(str) != 24 || !bson_oid_is_valid(str, 24)) return false;
        bson_oid_init_from_string(&s->oid, str);
        s->has_oid = true;
        return BSON_APPEND_OID(reply, "value", &s->oid);
    }
    if (s->has_oid && !strcmp(api, "bson_oid_to_string")) {
        char hex[25];
        bson_oid_to_string(&s->oid, hex);
        return BSON_APPEND_UTF8(reply, "value", hex);
    }
    if (s->has_oid && !strcmp(api, "bson_oid_get_time_t")) {
        return BSON_APPEND_INT64(reply, "value", (int64_t)bson_oid_get_time_t(&s->oid));
    }
    if (!strcmp(api, "bson_append_date_time")) {
        if (!bson_iter_init_find(&arg, req, "milliseconds") || !BSON_ITER_HOLDS_INT64(&arg)) return false;
        bson_reinit(&s->date);
        s->has_date = bson_append_date_time(&s->date, "date", -1, bson_iter_int64(&arg));
        return s->has_date && BSON_APPEND_DOCUMENT(reply, "value", &s->date);
    }
    if (s->has_date && !strcmp(api, "bson_iter_date_time")) {
        return bson_iter_init_find(&arg, &s->date, "date") && BSON_ITER_HOLDS_DATE_TIME(&arg)
            && BSON_APPEND_INT64(reply, "value", bson_iter_date_time(&arg));
    }
    return false;
}

int driver_bson_time_main(void) {
    bson_reader_t *reader = bson_reader_new_from_fd(STDIN_FILENO, false);
    const bson_t *request;
    bool eof = false, ok = true, seen = false;
    time_state_t s = {0};
    bson_init(&s.date);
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
    bson_destroy(&s.date);
    bson_reader_destroy(reader);
    return ok && eof && seen && !fflush(stdout) ? 0 : 2;
}
