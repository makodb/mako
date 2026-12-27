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

static bool log_query(command_log_t *log, const char *api, const bson_t *req, bson_t *result) {
    if (!strcmp(api, "mongoc_structured_log_get_named_level")) {
        mongoc_structured_log_level_t level = MONGOC_STRUCTURED_LOG_LEVEL_NOTICE;
        bool ok = mongoc_structured_log_get_named_level(text(req, "name"), &level);
        return BSON_APPEND_BOOL(result, "success", ok) && BSON_APPEND_INT32(result, "value", level);
    }
    if (!strcmp(api, "mongoc_structured_log_get_named_component")) {
        mongoc_structured_log_component_t id = MONGOC_STRUCTURED_LOG_COMPONENT_CONNECTION;
        bool ok = mongoc_structured_log_get_named_component(text(req, "name"), &id);
        return BSON_APPEND_BOOL(result, "success", ok) && BSON_APPEND_INT32(result, "value", id);
    }
    if (!strcmp(api, "mongoc_structured_log_opts_get_max_level_for_component")) {
        int id = component(req, "component");
        if (!log->options || id > MONGOC_STRUCTURED_LOG_COMPONENT_CONNECTION) return false;
        mongoc_structured_log_level_t level = mongoc_structured_log_opts_get_max_level_for_component(
            log->options, (mongoc_structured_log_component_t)id);
        return BSON_APPEND_BOOL(result, "success", true) && BSON_APPEND_INT32(result, "level", level);
    }
    const char prefix[] = "mongoc_structured_log_opts_";
    return !strncmp(api, prefix, sizeof prefix - 1) && invoke_logging(NULL, log, req, result);
}

int driver_runtime_main(const char *mode) {
    bool log_settings = !strcmp(mode, "--log-settings");
    bool library = !strcmp(mode, "--library");
    enum {NEW, ACTIVE, CLOSED} state = NEW;
    command_log_t log = {0};
    /* Invalid synthetic settings can produce unstructured warnings.
     * Keep stdout dedicated to BSON, even during initialization. */
    if (log_settings || library) mongoc_log_set_handler(NULL, NULL);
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
        } else if (state == ACTIVE && !log.options && library_closed() && !strcmp(api, "mongoc_cleanup")) {
            mongoc_cleanup();
            state = CLOSED;
        } else if (library) {
            ok = state == ACTIVE && library_query(api, request, &result);
        } else {
            ok = state == ACTIVE && (log_settings ? log_query(&log, api, request, &result)
                                                  : query(api, request, &result));
        }
        ok = ok && BSON_APPEND_BOOL(&result, "returned", true) &&
             BSON_APPEND_ARRAY(&result, "events", &empty) &&
             fwrite(bson_get_data(&result), 1, result.len, stdout) == result.len;
        bson_destroy(&empty);
        bson_destroy(&result);
    }
    if (log.options) mongoc_structured_log_opts_destroy(log.options);
    if (state == ACTIVE) mongoc_cleanup();
    bson_reader_destroy(reader);
    return ok && eof && state == CLOSED && !fflush(stdout) ? 0 : 2;
}
