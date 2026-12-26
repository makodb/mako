/* Constructor-only KMS TLS cases. No key operation or auxiliary
 * process is permitted, including for rejected configuration tests. */
#include "driver.h"
#include <string.h>
#include <stdlib.h>

static bool permitted(const char *option) {
    static const char *keys[] = {"tls", "tlsInsecure", "tlsAllowInvalidCertificates",
        "tlsAllowInvalidHostnames", "tlsDisableCertificateRevocationCheck",
        "tlsDisableOCSPEndpointCheck", "tlsdisableocspendpointcheck", NULL};
    for (int i = 0; keys[i]; ++i) if (!strcmp(keys[i], option)) return true;
    return false;
}

void kms_tls_constructor(mongoc_client_t *client, const bson_t *req, bson_t *out) {
    const char *api = text(req, "api");
    const char *provider = text(req, "provider");
    bool automatic = !strcmp(api, "mongoc_client_enable_auto_encryption");
    if (!automatic && strcmp(api, "mongoc_client_encryption_new")) exit(2);
    if (strcmp(provider, "kmip") && strcmp(provider, "kmip:named")) exit(2);
    bson_t providers = BSON_INITIALIZER, kmip, tls = BSON_INITIALIZER, config;
    BSON_APPEND_DOCUMENT_BEGIN(&providers, provider, &kmip);
    BSON_APPEND_UTF8(&kmip, "endpoint", "127.0.0.1:1");
    bson_append_document_end(&providers, &kmip);
    subdoc(req, "options", &config);
    bson_iter_t it;
    if (bson_count_keys(&config) > 1 || !bson_iter_init(&it, &config)) exit(2);
    while (bson_iter_next(&it)) {
        if (!permitted(bson_iter_key(&it)) || !BSON_ITER_HOLDS_BOOL(&it)) exit(2);
    }
    BSON_APPEND_DOCUMENT(&tls, provider, &config);
    bson_error_t error = {0};
    bool success;
    if (automatic) {
        mongoc_auto_encryption_opts_t *opts = mongoc_auto_encryption_opts_new();
        mongoc_auto_encryption_opts_set_keyvault_namespace(opts, "fixture", "keys");
        mongoc_auto_encryption_opts_set_kms_providers(opts, &providers);
        mongoc_auto_encryption_opts_set_tls_opts(opts, &tls);
        mongoc_auto_encryption_opts_set_bypass_auto_encryption(opts, true);
        success = mongoc_client_enable_auto_encryption(client, opts, &error);
        mongoc_auto_encryption_opts_destroy(opts);
    } else {
        mongoc_client_encryption_opts_t *opts = mongoc_client_encryption_opts_new();
        mongoc_client_encryption_opts_set_keyvault_client(opts, client);
        mongoc_client_encryption_opts_set_keyvault_namespace(opts, "fixture", "keys");
        mongoc_client_encryption_opts_set_kms_providers(opts, &providers);
        mongoc_client_encryption_opts_set_tls_opts(opts, &tls);
        mongoc_client_encryption_t *enc = mongoc_client_encryption_new(opts, &error);
        success = enc != NULL;
        if (enc) mongoc_client_encryption_destroy(enc);
        mongoc_client_encryption_opts_destroy(opts);
    }
    BSON_APPEND_BOOL(out, "success", success);
    BSON_APPEND_BOOL(out, "tlsRequired", strstr(error.message, "TLS is required") != NULL);
    BSON_APPEND_BOOL(out, "insecure", strstr(error.message, "Insecure TLS options prohibited") != NULL);
    BSON_APPEND_BOOL(out, "invalid", error.code == MONGOC_ERROR_CLIENT_INVALID_ENCRYPTION_ARG);
    bson_destroy(&config);
    bson_destroy(&tls);
    bson_destroy(&providers);
}
