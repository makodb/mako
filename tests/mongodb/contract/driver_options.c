/* libmongoc option object lifetimes. No key material or server is needed. */
#include "driver.h"
#include <stdlib.h>
#include <string.h>

static mongoc_kms_connect_callback_t *callback;
static int first_token, second_token;

static mongoc_stream_t *unused_connect(mongoc_kms_connect_callback_params_t *params) {
    (void)params;
    exit(2); /* A getter must never initiate a connection. */
}

static bool connect_option(const char *name, const bson_t *req, bson_t *out) {
    if (!callback) {
        if (!strcmp(name, "new")) callback = mongoc_kms_connect_callback_new(unused_connect);
        else if (!strcmp(name, "new_with_user_data"))
            callback = mongoc_kms_connect_callback_new_with_user_data(unused_connect, &first_token);
        else return false;
        return BSON_APPEND_BOOL(out, "value", callback != NULL);
    }
    if (!strcmp(name, "destroy")) {
        mongoc_kms_connect_callback_destroy(callback);
        callback = NULL;
    } else if (!strcmp(name, "get_fn")) {
        return BSON_APPEND_BOOL(out, "value", mongoc_kms_connect_callback_get_fn(callback) == unused_connect);
    } else if (!strcmp(name, "get_user_data")) {
        void *token = mongoc_kms_connect_callback_get_user_data(callback);
        const char *s = !token ? "none" : token == &first_token ? "first" : token == &second_token ? "second" : "other";
        return BSON_APPEND_UTF8(out, "value", s);
    } else if (!strcmp(name, "set_user_data")) {
        const char *s = text(req, "token");
        if (strcmp(s, "none") && strcmp(s, "second")) return false;
        mongoc_kms_connect_callback_set_user_data(callback, strcmp(s, "none") ? &second_token : NULL);
    } else return false;
    return true;
}

static mongoc_client_encryption_encrypt_opts_t *encrypt;
static mongoc_client_encryption_encrypt_string_opts_t *group;
static mongoc_client_encryption_encrypt_string_prefix_opts_t *prefix;
static mongoc_client_encryption_encrypt_string_suffix_opts_t *suffix;
static mongoc_client_encryption_encrypt_string_substring_opts_t *substring;

static int32_t length(const bson_t *req) {
    bson_iter_t it;
    if (!bson_iter_init_find(&it, req, "length") || !BSON_ITER_HOLDS_INT32(&it)) exit(2);
    return bson_iter_int32(&it);
}

static bool enabled(const bson_t *req) {
    bson_iter_t it;
    if (!bson_iter_init_find(&it, req, "enabled") || !BSON_ITER_HOLDS_BOOL(&it)) exit(2);
    return bson_iter_bool(&it);
}

/* The deprecated names have the same signatures. Select the actual
 * entry point for the history without changing the argument types. */
#pragma GCC diagnostic push
#pragma GCC diagnostic ignored "-Wdeprecated-declarations"
#define OPTION(fn) (legacy ? mongoc_client_encryption_encrypt_text_##fn : mongoc_client_encryption_encrypt_string_##fn)
#define CHILD(kind) \
    if (!strcmp(name, #kind "_opts_new") && !kind) { \
        kind = OPTION(kind##_opts_new)(); \
        return BSON_APPEND_BOOL(out, "value", kind != NULL); \
    } \
    if (kind && !strcmp(name, #kind "_opts_destroy")) { \
        OPTION(kind##_opts_destroy)(kind); \
        kind = NULL; \
        return true; \
    } \
    if (kind && !strcmp(name, #kind "_opts_set_str_min_query_length")) { \
        OPTION(kind##_opts_set_str_min_query_length)(kind, length(req)); \
        return true; \
    } \
    if (kind && !strcmp(name, #kind "_opts_set_str_max_query_length")) { \
        OPTION(kind##_opts_set_str_max_query_length)(kind, length(req)); \
        return true; \
    } \
    if (kind && !strcmp(name, "opts_set_" #kind)) { \
        OPTION(opts_set_##kind)(group, kind); \
        return true; \
    }

static bool string_option(const char *name, const bson_t *req, bson_t *out) {
    if (!encrypt) {
        if (strcmp(name, "opts_new")) return false;
        encrypt = mongoc_client_encryption_encrypt_opts_new();
        return BSON_APPEND_BOOL(out, "value", encrypt != NULL);
    }
    if (!strcmp(name, "opts_destroy") && !group) {
        mongoc_client_encryption_encrypt_opts_destroy(encrypt);
        encrypt = NULL;
        return true;
    }
    if (group && !strcmp(name, "opts_set_string_opts")) {
        mongoc_client_encryption_encrypt_opts_set_string_opts(encrypt, group);
        return true;
    }
    if (group && !strcmp(name, "opts_set_text_opts")) {
        mongoc_client_encryption_encrypt_opts_set_text_opts(encrypt, group);
        return true;
    }
    bool legacy = !strncmp(name, "text_", 5);
    if (!legacy && strncmp(name, "string_", 7)) return false;
    name += legacy ? 5 : 7;
    if (!group) {
        if (strcmp(name, "opts_new")) return false;
        group = OPTION(opts_new)();
        return BSON_APPEND_BOOL(out, "value", group != NULL);
    }
    CHILD(prefix)
    CHILD(suffix)
    CHILD(substring)
    if (!strcmp(name, "substring_opts_set_str_max_length") && substring) {
        OPTION(substring_opts_set_str_max_length)(substring, length(req));
    } else if (!strcmp(name, "opts_set_case_sensitive")) {
        OPTION(opts_set_case_sensitive)(group, enabled(req));
    } else if (!strcmp(name, "opts_set_diacritic_sensitive")) {
        OPTION(opts_set_diacritic_sensitive)(group, enabled(req));
    } else if (!strcmp(name, "opts_destroy") && !prefix && !suffix && !substring) {
        OPTION(opts_destroy)(group);
        group = NULL;
    } else return false;
    return true;
}
#undef CHILD
#undef OPTION
#pragma GCC diagnostic pop

bool crypto_option(const char *api, const bson_t *req, bson_t *out) {
    const char conn[] = "mongoc_kms_connect_callback_";
    const char cipher[] = "mongoc_client_encryption_encrypt_";
    if (!strncmp(api, conn, sizeof conn - 1)) return connect_option(api + sizeof conn - 1, req, out);
    if (!strncmp(api, cipher, sizeof cipher - 1)) return string_option(api + sizeof cipher - 1, req, out);
    return false;
}

bool crypto_options_closed(void) {
    return !encrypt && !group && !substring && !prefix && !suffix && !callback;
}
