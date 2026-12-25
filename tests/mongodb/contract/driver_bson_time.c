/* Public libbson calls in one isolated local process per program. */
#include "driver.h"

#include <errno.h>
#include <string.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

typedef struct {
    bson_context_t *context;
    bool owned;
    bson_oid_t oid;
    bool has_oid;
    bson_t date;
    bool has_date;
} time_state_t;

static uint32_t counter(const bson_oid_t *id) {
    return ((uint32_t)id->bytes[9] << 16) | ((uint32_t)id->bytes[10] << 8) | id->bytes[11];
}

/* Observe one period without setting private context fields or retaining a
 * quarter gigabyte of ids. Report counts and the actual rollover samples. */
static bool cycle_sample(bson_t *out) {
    const uint32_t modulus = 1u << 24;
    bson_oid_t first, prior, current, before = {0}, after = {0};
    int32_t advances = 0, process_changes = 0, wraps = 0, wrap_at = 0;
    bson_oid_init(&first, NULL);
    prior = first;
    for (uint32_t i = 1; i <= modulus; ++i) {
        bson_oid_init(&current, NULL);
        if (counter(&current) == (counter(&prior) + 1) % modulus) ++advances;
        if (memcmp(current.bytes + 4, prior.bytes + 4, 5)) ++process_changes;
        if (counter(&current) < counter(&prior)) {
            ++wraps;
            wrap_at = (int32_t)i;
            before = prior;
            after = current;
        }
        prior = current;
    }
    return BSON_APPEND_INT32(out, "advances", advances) && BSON_APPEND_INT32(out, "wraps", wraps)
        && BSON_APPEND_INT32(out, "processChanges", process_changes) && BSON_APPEND_INT32(out, "wrapAt", wrap_at)
        && BSON_APPEND_OID(out, "first", &first) && BSON_APPEND_OID(out, "last", &prior)
        && BSON_APPEND_OID(out, "preWrap", &before) && BSON_APPEND_OID(out, "postWrap", &after);
}

/* This standalone libbson adapter is single-threaded. Only the parent
 * writes to the result stream. The child sends two ids over its own pipe. */
static bool fork_sample(bson_t *out, bson_context_t *context) {
    bson_oid_t before, pair[2], parent;
    bson_oid_init(&before, context);
    int fd[2];
    if (pipe(fd) < 0) return false;
    pid_t child = fork();
    if (child == 0) {
        close(fd[0]);
        bson_oid_init(&pair[0], context);
        bson_oid_init(&pair[1], context);
        ssize_t n;
        do {
            n = write(fd[1], pair, sizeof(pair));
        } while (n == -1 && errno == EINTR);
        _exit(n == (ssize_t)sizeof(pair) ? 0 : 1);
    }
    close(fd[1]);
    if (child < 0) {
        close(fd[0]);
        return false;
    }
    size_t received = 0;
    while (received < sizeof(pair)) {
        ssize_t n = read(fd[0], ((uint8_t *)pair) + received, sizeof(pair) - received);
        if (n < 0 && errno == EINTR) continue;
        if (n <= 0) break;
        received += (size_t)n;
    }
    close(fd[0]);
    int status;
    pid_t waited;
    do {
        waited = waitpid(child, &status, 0);
    } while (waited == -1 && errno == EINTR);
    if (waited != child || !WIFEXITED(status) || WEXITSTATUS(status) || received != sizeof(pair)) return false;
    bson_oid_init(&parent, context);
    return BSON_APPEND_OID(out, "before", &before) && BSON_APPEND_OID(out, "child", &pair[0])
        && BSON_APPEND_OID(out, "childNext", &pair[1]) && BSON_APPEND_OID(out, "parent", &parent);
}

static bool generated(time_state_t *s, const bson_t *req, bson_t *reply) {
    const char *mode = text(req, "sample");
    bson_t sample;
    if (!BSON_APPEND_DOCUMENT_BEGIN(reply, "value", &sample)) return false;
    bool ok = BSON_APPEND_INT64(&sample, "start", (int64_t)time(NULL));
    if (!strcmp(mode, "cycle") && !s->context) ok = ok && cycle_sample(&sample);
    else if (!strcmp(mode, "fork")) ok = ok && fork_sample(&sample, s->context);
    else ok = false;
    ok = ok && BSON_APPEND_INT64(&sample, "end", (int64_t)time(NULL));
    return bson_append_document_end(reply, &sample) && ok;
}

static bool observe(time_state_t *s, const bson_t *req, bson_t *reply) {
    const char *api = text(req, "api");
    bson_iter_t arg;
    if (!strcmp(api, "bson_context_new") && !s->context) {
        const char *flag = text(req, "flag");
        if (!strcmp(flag, "BSON_CONTEXT_NONE")) s->context = bson_context_new(BSON_CONTEXT_NONE);
        else if (!strcmp(flag, "BSON_CONTEXT_DISABLE_PID_CACHE")) {
            s->context = bson_context_new(BSON_CONTEXT_DISABLE_PID_CACHE);
        } else return false;
        s->owned = s->context != NULL;
        return s->owned && BSON_APPEND_BOOL(reply, "value", true);
    }
    if (!strcmp(api, "bson_context_get_default") && !s->context) {
        s->context = bson_context_get_default();
        return s->context && BSON_APPEND_BOOL(reply, "value", true);
    }
    if (!strcmp(api, "bson_context_destroy") && s->owned) {
        bson_context_destroy(s->context);
        s->context = NULL;
        s->owned = false;
        return BSON_APPEND_BOOL(reply, "value", true);
    }
    if (!strcmp(api, "bson_oid_init")) return generated(s, req, reply);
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
    if (s.owned) {
        bson_context_destroy(s.context);
        ok = false;
    }
    bson_destroy(&s.date);
    bson_reader_destroy(reader);
    return ok && eof && seen && !fflush(stdout) ? 0 : 2;
}
