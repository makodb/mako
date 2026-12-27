/* Parser-only mode never creates clients. Separate prose mode also checks
 * construction and disposal of a local client with public test strings. */
#include "driver.h"

#define MONGOC_COMPILATION
#include <mongoc/mongoc-uri-private.h>
#undef MONGOC_COMPILATION

#include <stdlib.h>
#include <string.h>
#include <unistd.h>

typedef struct {
    mongoc_uri_t *uri;
    mongoc_uri_t *copy;
    const mongoc_read_prefs_t *prefs;
    const mongoc_read_concern_t *concern;
    bool warned;
    bool dns;
    bson_t *diagnostics;
    uint32_t count;
} parser_t;

static void parser_log(mongoc_log_level_t level, const char *domain, const char *message, void *data) {
    (void)domain;
    parser_t *parser = data;
    if (level == MONGOC_LOG_LEVEL_WARNING) parser->warned = true;
    if (parser->diagnostics) {
        char key[16];
        const char *name;
        bson_uint32_to_string(parser->count++, &name, key, sizeof key);
        bson_t child;
        BSON_APPEND_DOCUMENT_BEGIN(parser->diagnostics, name, &child);
        BSON_APPEND_UTF8(&child, "level", level == MONGOC_LOG_LEVEL_WARNING ? "warning" :
                         level == MONGOC_LOG_LEVEL_ERROR ? "error" :
                         parser->dns && level == MONGOC_LOG_LEVEL_TRACE ? "trace" : "other");
        BSON_APPEND_UTF8(&child, "text", message);
        bson_append_document_end(parser->diagnostics, &child);
    }
}

static void host_list(bson_t *result, const mongoc_host_list_t *host) {
    bson_t hosts = BSON_INITIALIZER;
    for (uint32_t i = 0; host; host = host->next, ++i) {
        char key[16];
        const char *name;
        bson_uint32_to_string(i, &name, key, sizeof key);
        bson_t child;
        BSON_APPEND_DOCUMENT_BEGIN(&hosts, name, &child);
        BSON_APPEND_UTF8(&child, "host", host->host);
        BSON_APPEND_INT32(&child, "port", host->port);
        bson_append_document_end(&hosts, &child);
    }
    BSON_APPEND_ARRAY(result, "value", &hosts);
    bson_destroy(&hosts);
}

static void names(bson_t *result, const bson_t *options) {
    bson_t values = BSON_INITIALIZER;
    bson_iter_t iter;
    if (!bson_iter_init(&iter, options)) exit(2);
    for (uint32_t i = 0; bson_iter_next(&iter); ++i) {
        char key[16];
        const char *name;
        bson_uint32_to_string(i, &name, key, sizeof key);
        BSON_APPEND_UTF8(&values, name, bson_iter_key(&iter));
    }
    BSON_APPEND_ARRAY(result, "value", &values);
    bson_destroy(&values);
}

/* Keys use ASCII case-insensitive comparison. Preserve original BSON
 * value types and leave list elements, tags and string values alone. */
static void options_doc(bson_t *result, const char *name, const bson_t *options) {
    bson_t values;
    bson_iter_t iter;
    BSON_APPEND_DOCUMENT_BEGIN(result, name, &values);
    if (!bson_iter_init(&iter, options)) exit(2);
    while (bson_iter_next(&iter)) {
        char *key = bson_strdup(bson_iter_key(&iter));
        for (char *p = key; *p; ++p) if (*p >= 'A' && *p <= 'Z') *p += 'a' - 'A';
        if (BSON_ITER_HOLDS_DOCUMENT(&iter)) {
            bson_t inner;
            const uint8_t *data;
            uint32_t len;
            bson_iter_document(&iter, &len, &data);
            if (!bson_init_static(&inner, data, len)) exit(2);
            options_doc(&values, key, &inner);
            bson_destroy(&inner);
        } else {
            BSON_APPEND_VALUE(&values, key, bson_iter_value(&iter));
        }
        bson_free(key);
    }
    bson_append_document_end(result, &values);
}

static bool get_string(bson_t *out, const char *value) {
    return value ? BSON_APPEND_UTF8(out, "value", value) : BSON_APPEND_NULL(out, "value");
}

static bool parse_call(parser_t *parser, const bson_t *req, bson_t *out) {
    const char *api = text(req, "api");
    mongoc_uri_t *uri = parser->uri;
    if (bson_has_field(req, "option")) return driver_uri_option(uri, req, out);
    if (!strcmp(api, "mongoc_uri_unescape")) {
        char *decoded = mongoc_uri_unescape(text(req, "value"));
        bool ok = get_string(out, decoded) && decoded != NULL;
        bson_free(decoded);
        return ok;
    }
    if (!strcmp(api, "mongoc_uri_new")) {
        if (uri) exit(2);
        parser->uri = mongoc_uri_new(text(req, "uri"));
        return parser->uri != NULL;
    }
    if (!strcmp(api, "mongoc_uri_new_for_host_port")) {
        bson_iter_t it;
        if (uri || !bson_iter_init_find(&it, req, "port") || !BSON_ITER_HOLDS_INT32(&it)) exit(2);
        int32_t port = bson_iter_int32(&it);
        if (port < 1 || port > UINT16_MAX) exit(2);
        parser->uri = mongoc_uri_new_for_host_port(text(req, "host"), (uint16_t)port);
        return parser->uri != NULL;
    }
    if (!strcmp(api, "mongoc_uri_new_with_error")) {
        if (uri) exit(2);
        bson_error_t error = {0};
        parser->uri = mongoc_uri_new_with_error(text(req, "uri"), &error);
        BSON_APPEND_BOOL(out, "hasError", error.code != 0 && error.message[0]);
        if (!parser->uri) {
            if (parser->diagnostics) BSON_APPEND_UTF8(out, "message", error.message);
            const bool argument = error.domain == MONGOC_ERROR_COMMAND && error.code == MONGOC_ERROR_COMMAND_INVALID_ARG;
            BSON_APPEND_BOOL(out, "invalidArgument", argument);
            BSON_APPEND_BOOL(out, "invalidDatabase", argument && strstr(error.message, "Invalid database specifier"));
        }
        return parser->uri != NULL;
    }
    if (!uri) return false;
    if (!strcmp(api, "mongoc_uri_get_hosts")) {
        host_list(out, mongoc_uri_get_hosts(uri));
    } else if (!strcmp(api, "mongoc_uri_get_options")) {
        options_doc(out, "value", mongoc_uri_get_options(uri));
    } else if (!strcmp(api, "mongoc_uri_get_credentials")) {
        options_doc(out, "value", mongoc_uri_get_credentials(uri));
    } else if (!strcmp(api, "mongoc_uri_get_compressors")) {
        names(out, mongoc_uri_get_compressors(uri));
    } else if (!strcmp(api, "mongoc_uri_get_mechanism_properties")) {
        bson_t props;
        if (!mongoc_uri_get_mechanism_properties(uri, &props)) return false;
        options_doc(out, "value", &props);
        bson_destroy(&props);
    } else if (!strcmp(api, "mongoc_uri_get_read_prefs_t")) {
        parser->prefs = mongoc_uri_get_read_prefs_t(uri);
        return parser->prefs != NULL;
    } else if (!strcmp(api, "mongoc_read_prefs_get_tags") && parser->prefs) {
        BSON_APPEND_ARRAY(out, "value", mongoc_read_prefs_get_tags(parser->prefs));
    } else if (!strcmp(api, "mongoc_read_prefs_get_mode") && parser->prefs) {
        BSON_APPEND_INT32(out, "value", mongoc_read_prefs_get_mode(parser->prefs));
    } else if (!strcmp(api, "mongoc_read_prefs_get_max_staleness_seconds") && parser->prefs) {
        BSON_APPEND_INT64(out, "value", mongoc_read_prefs_get_max_staleness_seconds(parser->prefs));
    } else if (!strcmp(api, "mongoc_uri_get_read_concern")) {
        parser->concern = mongoc_uri_get_read_concern(uri);
        return parser->concern != NULL;
    } else if (!strcmp(api, "mongoc_read_concern_get_level") && parser->concern) {
        return get_string(out, mongoc_read_concern_get_level(parser->concern));
    } else if (!strcmp(api, "mongoc_uri_get_tls")) {
        BSON_APPEND_BOOL(out, "value", mongoc_uri_get_tls(uri));
    } else if (!strcmp(api, "mongoc_uri_set_mechanism_properties")) {
        bson_t props;
        subdoc(req, "value", &props);
        bool ok = mongoc_uri_set_mechanism_properties(uri, &props);
        bson_destroy(&props);
        return ok;
    } else if (!strcmp(api, "mongoc_uri_set_compressors")) {
        bson_iter_t it;
        if (!bson_iter_init_find(&it, req, "value")) exit(2);
        return mongoc_uri_set_compressors(uri, BSON_ITER_HOLDS_NULL(&it) ? NULL : text(req, "value"));
    } else if (!strcmp(api, "mongoc_uri_copy")) {
        if (parser->copy) exit(2);
        parser->copy = mongoc_uri_copy(uri);
        return parser->copy != NULL;
    } else if (!strcmp(api, "mongoc_uri_destroy")) {
        mongoc_uri_destroy(uri);
        /* Keep borrowed views tied to one owner. Promote the pending copy. */
        *parser = (parser_t){.uri = parser->copy};
    } else {
#define STRING_SETTER(method) if (!strcmp(api, #method)) return method(uri, text(req, "value"))
        STRING_SETTER(mongoc_uri_set_database);
        STRING_SETTER(mongoc_uri_set_username);
        STRING_SETTER(mongoc_uri_set_password);
        STRING_SETTER(mongoc_uri_set_auth_source);
        STRING_SETTER(mongoc_uri_set_auth_mechanism);
        STRING_SETTER(mongoc_uri_set_appname);
        STRING_SETTER(mongoc_uri_set_server_monitoring_mode);
#undef STRING_SETTER
#define STRING_OPTION(method) if (!strcmp(api, #method)) return get_string(out, method(uri))
        STRING_OPTION(mongoc_uri_get_string);
        STRING_OPTION(mongoc_uri_get_database);
        STRING_OPTION(mongoc_uri_get_srv_hostname);
        STRING_OPTION(mongoc_uri_get_username);
        STRING_OPTION(mongoc_uri_get_password);
        STRING_OPTION(mongoc_uri_get_auth_source);
        STRING_OPTION(mongoc_uri_get_auth_mechanism);
        STRING_OPTION(mongoc_uri_get_appname);
        STRING_OPTION(mongoc_uri_get_replica_set);
        STRING_OPTION(mongoc_uri_get_server_monitoring_mode);
        STRING_OPTION(mongoc_uri_get_srv_service_name);
#undef STRING_OPTION
        exit(2);
    }
    return true;
}

typedef struct {
    mongoc_client_t *client;
    const mongoc_uri_t *borrowed;
} prose_t;

static bool prose_call(prose_t *state, parser_t *parser, const bson_t *req, bson_t *out) {
    const char *api = text(req, "api");
    if (!strcmp(api, "mongoc_client_new")) {
        const char *uri = text(req, "uri");
        if (state->client || parser->uri ||
            (strcmp(uri, "mongodb://SENTINELuser5678:SENTINELpassword1234@localhost:27017/db") &&
             strcmp(uri, "mongodb://SENTINELuser5678:SENTINELpassword1234@localhost:99999/db"))) exit(2);
        state->client = mongoc_client_new(uri);
        return state->client != NULL;
    }
    if (!strcmp(api, "mongoc_client_get_uri")) {
        if (!state->client) return false;
        state->borrowed = mongoc_client_get_uri(state->client);
        return state->borrowed != NULL;
    }
    if (!strcmp(api, "mongoc_client_destroy")) {
        if (!state->client) return false;
        mongoc_client_destroy(state->client);
        *state = (prose_t){0};
        return true;
    }
    if (!strcmp(api, "mongoc_uri_get_string")) {
        const mongoc_uri_t *uri = state->client ? state->borrowed : parser->uri;
        if (!uri) return false;
        const char *s = mongoc_uri_get_string(uri);
        /* Never serialize the returned connection string. */
        BSON_APPEND_BOOL(out, "original", s && !strcmp(s, text(req, "matchesOriginal")));
        return s != NULL;
    }
    if (state->client || (strcmp(api, "mongoc_uri_new_with_error") && strcmp(api, "mongoc_uri_new") &&
                          strcmp(api, "mongoc_uri_destroy"))) exit(2);
    return parse_call(parser, req, out);
}

/* Run both constructors in isolation. A rejected parser input can
 * exercise the client's warning wrapper without starting a connection. */
static void disclosure_call(parser_t *parser, const bson_t *req, bson_t *out) {
    const char *api = text(req, "api");
    if (!strcmp(api, "mongoc_log_trace_enable") || !strcmp(api, "mongoc_log_trace_disable")) {
        if (!strcmp(api, "mongoc_log_trace_enable")) mongoc_log_trace_enable();
        else mongoc_log_trace_disable();
        BSON_APPEND_BOOL(out, "success", true);
        return;
    }
    bson_t records = BSON_INITIALIZER;
    bson_t result;
    BSON_APPEND_DOCUMENT_BEGIN(out, "result", &result);
    parser->diagnostics = &records;
    parser->count = 0;
    const char *input = text(req, "uri");
    mongoc_uri_t *uri;
    if (!strcmp(api, "mongoc_uri_new_with_error")) {
        bson_error_t error = {0};
        uri = mongoc_uri_new_with_error(input, &error);
        if (!uri) {
            BSON_APPEND_BOOL(&result, "hasError", error.domain != 0 && error.code != 0);
            BSON_APPEND_UTF8(&result, "message", error.message);
            mongoc_client_t *client = mongoc_client_new(input);
            BSON_APPEND_BOOL(&result, "clientAccepted", client != NULL);
            if (client) mongoc_client_destroy(client);
        }
    } else if (!strcmp(api, "mongoc_uri_new")) {
        uri = mongoc_uri_new(input);
    } else {
        exit(2);
    }
    BSON_APPEND_BOOL(&result, "accepted", uri != NULL);
    mongoc_uri_destroy(uri);
    parser->diagnostics = NULL;
    BSON_APPEND_ARRAY(&result, "diagnostics", &records);
    bson_destroy(&records);
    bson_append_document_end(out, &result);
}

static void validate_answer(parser_t *parser, const bson_t *req, bson_t *out) {
    if (!parser->uri || strcmp(text(req, "api"), "mongoc_uri_get_srv_hostname")) exit(2);
    bson_error_t error = {0};
    bool accepted = mongoc_uri_validate_srv_result(parser->uri, text(req, "srvAnswer"), &error);
    bson_t value;
    BSON_APPEND_DOCUMENT_BEGIN(out, "validation", &value);
    BSON_APPEND_BOOL(&value, "accepted", accepted);
    if (!accepted) {
        bool resolution = error.domain == MONGOC_ERROR_STREAM && error.code == MONGOC_ERROR_STREAM_NAME_RESOLUTION;
        BSON_APPEND_BOOL(&value, "nameResolution", resolution);
        BSON_APPEND_UTF8(&value, "message", error.message);
    }
    bson_append_document_end(out, &value);
}

static void apply_txt(parser_t *parser, const bson_t *req, bson_t *out) {
    if (!parser->uri) exit(2);
    bson_t logs = BSON_INITIALIZER;
    bson_t txt;
    BSON_APPEND_DOCUMENT_BEGIN(out, "txt", &txt);
    parser->diagnostics = &logs;
    parser->count = 0;
    parser->dns = true;
    bson_error_t error = {0};
    const char *record = text(req, "txtRecord");
    mongoc_log_trace_enable();
    bool applied = _mongoc_uri_apply_query_string(parser->uri, mstr_cstring(record), true, &error);
    mongoc_log_trace_disable();
    parser->dns = false;
    parser->diagnostics = NULL;
    BSON_APPEND_BOOL(&txt, "applied", applied);
    BSON_APPEND_BOOL(&txt, "tracing", MONGOC_TRACE_ENABLED);
    if (!applied) {
        const bool invalid = error.domain == MONGOC_ERROR_COMMAND && error.code == MONGOC_ERROR_COMMAND_INVALID_ARG;
        BSON_APPEND_BOOL(&txt, "invalidArgument", invalid);
        BSON_APPEND_UTF8(&txt, "message", error.message);
    }
    BSON_APPEND_ARRAY(&txt, "logs", &logs);
    bson_destroy(&logs);
    bson_append_document_end(out, &txt);
}

int driver_uri_main(const char *mode) {
    const bool prose = !strcmp(mode, "--uri-prose");
    const bool disclosure = !strcmp(mode, "--uri-disclosure");
    prose_t state = {0};
    parser_t parser = {0};
    mongoc_log_set_handler(parser_log, &parser);
    bson_reader_t *reader = bson_reader_new_from_fd(STDIN_FILENO, false);
    const bson_t *req;
    bool eof = false;
    while ((req = bson_reader_read(reader, &eof))) {
        bson_t result = BSON_INITIALIZER;
        bson_t empty = BSON_INITIALIZER;
        if (disclosure) {
            disclosure_call(&parser, req, &result);
        } else {
            if (!strcmp(mode, "--dns-srv") && bson_has_field(req, "srvAnswer")) validate_answer(&parser, req, &result);
            if (!strcmp(mode, "--dns-txt") && bson_has_field(req, "txtRecord")) apply_txt(&parser, req, &result);
            parser.warned = false;
            /* Diagnostics are requested only for registered synthetic strings. */
            bson_t records = BSON_INITIALIZER;
            parser.diagnostics = bson_has_field(req, "inspectDiagnostics") ? &records : NULL;
            parser.count = 0;
            bool success = prose ? prose_call(&state, &parser, req, &result) : parse_call(&parser, req, &result);
            if (parser.diagnostics) BSON_APPEND_ARRAY(&result, "diagnostics", &records);
            parser.diagnostics = NULL;
            bson_destroy(&records);
            BSON_APPEND_BOOL(&result, "warned", parser.warned);
            BSON_APPEND_BOOL(&result, "success", success);
        }
        BSON_APPEND_ARRAY(&result, "events", &empty);
        if (fwrite(bson_get_data(&result), 1, result.len, stdout) != result.len) exit(2);
        bson_destroy(&empty);
        bson_destroy(&result);
    }
    if (state.client) mongoc_client_destroy(state.client);
    mongoc_uri_destroy(parser.uri);
    mongoc_uri_destroy(parser.copy);
    bson_reader_destroy(reader);
    mongoc_log_set_handler(NULL, NULL);
    return eof && !fflush(stdout) ? 0 : 2;
}
