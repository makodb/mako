/* Public process-wide APIs, isolated from the other driver clients. */
#include "driver.h"
#include <errno.h>
#include <fcntl.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

static int number(const bson_t *req, const char *key) {
    bson_iter_t it;
    if (!bson_iter_init_find(&it, req, key) || !BSON_ITER_HOLDS_INT32(&it)) exit(2);
    return bson_iter_int32(&it);
}

static bool flag(const bson_t *req, const char *key) {
    bson_iter_t it;
    if (!bson_iter_init_find(&it, req, key) || !BSON_ITER_HOLDS_BOOL(&it)) exit(2);
    return bson_iter_bool(&it);
}

static struct {
    bson_t *messages;
    uint32_t count;
} handler;

static void capture(mongoc_log_level_t level, const char *domain, const char *message, void *context) {
    if (!handler.messages) exit(2);
    bson_t entry = BSON_INITIALIZER;
    BSON_APPEND_INT32(&entry, "level", level);
    BSON_APPEND_UTF8(&entry, "domain", domain);
    BSON_APPEND_UTF8(&entry, "message", message);
    BSON_APPEND_BOOL(&entry, "sameContext", context == &handler);
    char buffer[16];
    const char *key;
    bson_uint32_to_string(handler.count++, &key, buffer, sizeof buffer);
    if (!BSON_APPEND_DOCUMENT(handler.messages, key, &entry)) exit(2);
    bson_destroy(&entry);
}

/* Intercept the two streams only during the direct default-handler call.
 * Flush the binary protocol before redirecting the output descriptor. */
static bool default_log(mongoc_log_level_t level, const bson_t *req, bson_t *out) {
    FILE *captures[2] = {tmpfile(), tmpfile()};
    int saved[2];
    if (fflush(NULL)) return false;
    for (int i = 0; i < 2; ++i) {
        saved[i] = dup(i + 1);
        if (saved[i] < 0 || !captures[i] || dup2(fileno(captures[i]), i + 1) < 0) exit(2);
    }
    mongoc_log_default_handler(level, text(req, "domain"), text(req, "message"), NULL);
    if (fflush(NULL)) exit(2);
    bson_t value;
    BSON_APPEND_DOCUMENT_BEGIN(out, "value", &value);
    for (int i = 0; i < 2; ++i) {
        if (dup2(saved[i], i + 1) < 0 || close(saved[i])) exit(2);
        char data[512] = {0};
        rewind(captures[i]);
        size_t n = fread(data, 1, sizeof data, captures[i]);
        if (n == sizeof data || ferror(captures[i]) || fclose(captures[i])) exit(2);
        if (!bson_append_utf8(&value, i ? "err" : "out", -1, data, (int)n)) exit(2);
    }
    return bson_append_document_end(out, &value);
}

static bool logging(const char *api, const bson_t *req, bson_t *out) {
    if (!strcmp(api, "mongoc_log_set_handler")) {
        bool on = flag(req, "capture");
        mongoc_log_set_handler(on ? capture : NULL, on ? &handler : NULL);
    } else if (!strcmp(api, "mongoc_log_trace_enable")) {
        mongoc_log_trace_enable();
    } else if (!strcmp(api, "mongoc_log_trace_disable")) {
        mongoc_log_trace_disable();
    } else {
        int level = number(req, "level");
        if (level < MONGOC_LOG_LEVEL_ERROR || level > MONGOC_LOG_LEVEL_TRACE) return false;
        if (!strcmp(api, "mongoc_log_level_str")) {
            return BSON_APPEND_UTF8(out, "value", mongoc_log_level_str((mongoc_log_level_t)level));
        }
        if (!strcmp(api, "mongoc_log_default_handler")) {
            return default_log((mongoc_log_level_t)level, req, out);
        }
        if (strcmp(api, "mongoc_log")) return false;
        bson_t rows = BSON_INITIALIZER;
        handler.messages = &rows;
        handler.count = 0;
        mongoc_log((mongoc_log_level_t)level, text(req, "domain"), "value=%d", number(req, "number"));
        handler.messages = NULL;
        bool ok = BSON_APPEND_ARRAY(out, "value", &rows);
        bson_destroy(&rows);
        return ok;
    }
    return true;
}

static bool entropy(const char *api, const bson_t *req, bson_t *out) {
    if (!strcmp(api, "mongoc_rand_status")) return BSON_APPEND_INT32(out, "value", mongoc_rand_status());
    unsigned char bytes[32];
    if (number(req, "size") != (int)sizeof bytes) return false;
    FILE *source = fopen("/dev/urandom", "rb");
    if (!source) return false;
    size_t n = fread(bytes, 1, sizeof bytes, source);
    if (fclose(source) || n != sizeof bytes) return false;
    if (!strcmp(api, "mongoc_rand_seed")) {
        mongoc_rand_seed(bytes, sizeof bytes);
    } else if (!strcmp(api, "mongoc_rand_add")) {
        bson_iter_t it;
        if (!bson_iter_init_find(&it, req, "entropy") || !BSON_ITER_HOLDS_DOUBLE(&it)) return false;
        mongoc_rand_add(bytes, sizeof bytes, bson_iter_double(&it));
    } else return false;
    return true;
}

static mongoc_stream_t *file;

static bool file_call(const char *api, const bson_t *req, bson_t *out) {
    if (!strcmp(api, "mongoc_stream_file_new_for_path")) {
        if (file) return false;
        const char *mode = text(req, "mode");
        bool create = !strcmp(mode, "create");
        if (!create && strcmp(mode, "read")) return false;
        int flags = create ? O_WRONLY | O_EXCL | O_CREAT : O_RDONLY;
        errno = 0;
        file = mongoc_stream_file_new_for_path("payload", flags, 0600);
        int error = errno;
        bson_t value;
        BSON_APPEND_DOCUMENT_BEGIN(out, "value", &value);
        if (file) BSON_APPEND_BOOL(&value, "created", true);
        else if (error == ENOENT) BSON_APPEND_BOOL(&value, "missing", true);
        else if (error == EEXIST) BSON_APPEND_BOOL(&value, "exists", true);
        else BSON_APPEND_INT32(&value, "otherError", error);
        return bson_append_document_end(out, &value);
    }
    if (!file) return false;
    if (!strcmp(api, "mongoc_stream_write")) {
        const char *s = text(req, "data");
        return BSON_APPEND_INT64(out, "value", mongoc_stream_write(file, (void *)s, strlen(s), 1000));
    }
    if (!strcmp(api, "mongoc_stream_flush")) return BSON_APPEND_INT32(out, "value", mongoc_stream_flush(file));
    if (!strcmp(api, "mongoc_stream_close")) return BSON_APPEND_INT32(out, "value", mongoc_stream_close(file));
    if (!strcmp(api, "mongoc_stream_read")) {
        char data[64] = {0};
        int size = number(req, "size");
        if (size <= 0 || size > (int)sizeof data) return false;
        ssize_t n = mongoc_stream_read(file, data, (size_t)size, (size_t)size, 1000);
        bson_t value;
        BSON_APPEND_DOCUMENT_BEGIN(out, "value", &value);
        BSON_APPEND_INT64(&value, "count", n);
        if (n > 0) bson_append_utf8(&value, "data", -1, data, (int)n);
        return bson_append_document_end(out, &value);
    }
    if (strcmp(api, "mongoc_stream_destroy")) return false;
    mongoc_stream_destroy(file);
    file = NULL;
    return true;
}

static struct {
    mongoc_client_t *client;
    int attempts;
    int waits;
    int64_t sleep;
    bool wrong_context;
    bool wrong_host;
    bool installed;
} probe;

static mongoc_stream_t *refuse(const mongoc_uri_t *uri, const mongoc_host_list_t *host, void *context,
                               bson_error_t *error) {
    probe.attempts++;
    if (context != &probe) probe.wrong_context = true;
    if (!uri || strcmp(host->host, "127.0.0.1") || host->port != 27017) probe.wrong_host = true;
    bson_set_error(error, MONGOC_ERROR_STREAM, MONGOC_ERROR_STREAM_NAME_RESOLUTION, "private test initiator");
    return NULL;
}

static void pause_scan(int64_t usec, void *context) {
    if (context != &probe) probe.wrong_context = true;
    probe.sleep += usec;
    probe.waits++;
    mongoc_usleep_default_impl(usec, NULL);
}

static bool scan_call(const char *api, const bson_t *req, bson_t *out) {
    if (!strcmp(api, "mongoc_client_new")) {
        if (probe.client || number(req, "timeoutMS") != 900) return false;
        const char *uri = "mongodb://127.0.0.1/?serverSelectionTimeoutMS=900";
        if (bson_has_field(req, "tryOnce")) {
            uri = flag(req, "tryOnce")
                ? "mongodb://127.0.0.1/?serverSelectionTimeoutMS=900&serverSelectionTryOnce=true"
                : "mongodb://127.0.0.1/?serverSelectionTimeoutMS=900&serverSelectionTryOnce=false";
        }
        probe.client = mongoc_client_new(uri);
        probe.installed = false;
        return BSON_APPEND_BOOL(out, "value", probe.client != NULL);
    }
    if (!probe.client) return false;
    if (!strcmp(api, "mongoc_client_set_stream_initiator")) {
        mongoc_client_set_stream_initiator(probe.client, refuse, &probe);
        probe.installed = true;
    } else if (!strcmp(api, "mongoc_client_set_usleep_impl")) {
        mongoc_client_set_usleep_impl(probe.client, pause_scan, &probe);
    } else if (!strcmp(api, "mongoc_client_select_server") && probe.installed) {
        bson_error_t error = {0};
        mongoc_server_description_t *server = mongoc_client_select_server(probe.client, true, NULL, &error);
        bson_t value;
        BSON_APPEND_DOCUMENT_BEGIN(out, "value", &value);
        BSON_APPEND_BOOL(&value, "selected", server != NULL);
        BSON_APPEND_BOOL(&value, "selectionError", error.domain == MONGOC_ERROR_SERVER_SELECTION &&
                        error.code == MONGOC_ERROR_SERVER_SELECTION_FAILURE);
        BSON_APPEND_BOOL(&value, "sameContext", !probe.wrong_context);
        BSON_APPEND_BOOL(&value, "sameHost", !probe.wrong_host);
        BSON_APPEND_INT32(&value, "attempts", probe.attempts);
        BSON_APPEND_INT32(&value, "waits", probe.waits);
        BSON_APPEND_INT64(&value, "sleep", probe.sleep);
        mongoc_server_description_destroy(server);
        return bson_append_document_end(out, &value);
    } else if (!strcmp(api, "mongoc_client_destroy")) {
        mongoc_client_destroy(probe.client);
        probe.client = NULL;
    } else return false;
    return true;
}

bool library_query(const char *api, const bson_t *req, bson_t *out) {
    if (bson_has_field(req, "discoveryFixture") || bson_has_field(req, "topologyProbe") ||
        bson_has_field(req, "initialSettings"))
        return discovery_query(api, req, out);
    if (bson_has_field(req, "selectionFixture") || bson_has_field(req, "rttFixture") ||
        bson_has_field(req, "clockFixture"))
        return selection_query(api, req, out);
    if (!strcmp(api, "mongoc_handshake_data_append")) {
        bool ok = mongoc_handshake_data_append(text(req, "driverName"), text(req, "driverVersion"),
                                               text(req, "platform"));
        return BSON_APPEND_BOOL(out, "value", ok);
    }
    if (!strncmp(api, "mongoc_log", 10)) return logging(api, req, out);
    if (!strncmp(api, "mongoc_rand_", 12)) return entropy(api, req, out);
    if (!strncmp(api, "mongoc_stream_", 14)) return file_call(api, req, out);
    if (crypto_option(api, req, out)) return true;
    if (!strncmp(api, "mongoc_client_", 14)) return scan_call(api, req, out);
    return false;
}

bool library_closed(void) {
    return !probe.client && !file && crypto_options_closed() && discovery_handles_closed();
}
