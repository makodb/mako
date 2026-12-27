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

static void construct(mongoc_client_t *client, bool automatic, const bson_t *providers,
                      const bson_t *tls, bson_t *out);

void kms_tls_constructor(mongoc_client_t *client, const bson_t *req, bson_t *out) {
    const char *api = text(req, "api");
    bool automatic = !strcmp(api, "mongoc_client_enable_auto_encryption");
    if (!automatic && strcmp(api, "mongoc_client_encryption_new")) exit(2);
    if (bson_has_field(req, "kmsSetup")) {
        bson_t docs, options;
        if (bson_has_field(req, "kmsTLS")) exit(2);
        subdoc(req, "providers", &docs);
        subdoc(req, "tls", &options);
        /* Python requires a registered input. No encryption
         * operation may use the test values or open a TLS file. */
        if (bson_empty(&docs) || bson_count_keys(&options) > 1) exit(2);
        construct(client, automatic, &docs, &options, out);
        bson_destroy(&options);
        bson_destroy(&docs);
        return;
    }
    const char *provider = text(req, "provider");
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
    construct(client, automatic, &providers, &tls, out);
    bson_destroy(&config);
    bson_destroy(&tls);
    bson_destroy(&providers);
}

static void construct(mongoc_client_t *client, bool automatic, const bson_t *providers,
                      const bson_t *tls, bson_t *out) {
    bson_error_t error = {0};
    bool success;
    if (automatic) {
        mongoc_auto_encryption_opts_t *opts = mongoc_auto_encryption_opts_new();
        mongoc_auto_encryption_opts_set_keyvault_namespace(opts, "fixture", "keys");
        mongoc_auto_encryption_opts_set_kms_providers(opts, providers);
        if (!bson_empty(tls)) mongoc_auto_encryption_opts_set_tls_opts(opts, tls);
        mongoc_auto_encryption_opts_set_bypass_auto_encryption(opts, true);
        success = mongoc_client_enable_auto_encryption(client, opts, &error);
        mongoc_auto_encryption_opts_destroy(opts);
    } else {
        mongoc_client_encryption_opts_t *opts = mongoc_client_encryption_opts_new();
        mongoc_client_encryption_opts_set_keyvault_client(opts, client);
        mongoc_client_encryption_opts_set_keyvault_namespace(opts, "fixture", "keys");
        mongoc_client_encryption_opts_set_kms_providers(opts, providers);
        if (!bson_empty(tls)) mongoc_client_encryption_opts_set_tls_opts(opts, tls);
        mongoc_client_encryption_t *enc = mongoc_client_encryption_new(opts, &error);
        success = enc != NULL;
        if (enc) mongoc_client_encryption_destroy(enc);
        mongoc_client_encryption_opts_destroy(opts);
    }
    BSON_APPEND_BOOL(out, "success", success);
    BSON_APPEND_BOOL(out, "tlsRequired", strstr(error.message, "TLS is required") != NULL);
    BSON_APPEND_BOOL(out, "insecure", strstr(error.message, "Insecure TLS options prohibited") != NULL);
    BSON_APPEND_BOOL(out, "invalid", error.code == MONGOC_ERROR_CLIENT_INVALID_ENCRYPTION_ARG);
}

/* KMS transport probes. Every stream connects to the one loopback peer
 * created by the Python observer. No credential or payload is logged. */
#include <arpa/inet.h>

#define KMS_HOST "kmip.example.test"
#define KMS_ADDRESS KMS_HOST ":5696"

typedef struct {
    uint16_t port;
    bool proxy;
    bool https;
    int32_t calls, delivered;
} service_t;

static bool tunnel(mongoc_stream_t *stream) {
    char request[] = "CONNECT " KMS_ADDRESS " HTTP/1.1\r\nHost: " KMS_ADDRESS "\r\n\r\n";
    mongoc_iovec_t iov = {.iov_base = request, .iov_len = sizeof request - 1};
    if (mongoc_stream_writev(stream, &iov, 1, 3500) != (ssize_t)(sizeof request - 1)) return false;
    const char ok[] = "HTTP/1.1 200 Connection Established\r\n\r\n";
    char response[sizeof ok - 1];
    return mongoc_stream_read(stream, response, sizeof response, sizeof response, 3500) == (ssize_t)sizeof response &&
           !memcmp(response, ok, sizeof response);
}

static mongoc_stream_t *local_kmip(mongoc_kms_connect_callback_params_t *params) {
    service_t *service = mongoc_kms_connect_callback_params_get_user_data(params);
    if (++service->calls > 8 || strcmp(mongoc_kms_connect_callback_params_get_host(params), KMS_HOST) ||
        mongoc_kms_connect_callback_params_get_port(params) != 5696) exit(2);
    mongoc_socket_t *sock = mongoc_socket_new(AF_INET, SOCK_STREAM, 0);
    struct sockaddr_in endpoint = {
        .sin_family = AF_INET, .sin_port = htons(service->port), .sin_addr.s_addr = htonl(INADDR_LOOPBACK)};
    if (!sock || mongoc_socket_connect(sock, (struct sockaddr *)&endpoint, sizeof endpoint,
                                      bson_get_monotonic_time() + 3500000) != 0) exit(2);
    mongoc_stream_t *stream = mongoc_stream_socket_new(sock);
    if (!stream) exit(2);
    if (service->https) {
        mongoc_ssl_opt_t tls = *mongoc_ssl_opt_get_default();
        tls.ca_file = "proxy/ca.pem";
        bson_error_t err = {0};
        stream = mongoc_stream_tls_new_with_hostname(stream, "localhost", &tls, 1);
        if (!stream || !mongoc_stream_tls_handshake_block(stream, "localhost", 3500, &err)) exit(2);
    }
    if (service->proxy && !tunnel(stream)) exit(2);
    ++service->delivered;
    return stream;
}

void kmip_stream(mongoc_client_t *client, const bson_t *req, bson_t *out) {
    if (strcmp(text(req, "api"), "mongoc_client_encryption_create_datakey")) exit(2);
    bson_iter_t pos;
    if (!bson_iter_init_find(&pos, req, "servicePort") || !BSON_ITER_HOLDS_INT32(&pos)) exit(2);
    int32_t port = bson_iter_int32(&pos);
    if (port < 1024 || port > 65535) exit(2);
    const char *route = text(req, "route");
    const bool https = !strcmp(route, "https");
    const bool proxy = https || !strcmp(route, "http");
    if (!proxy && strcmp(route, "local")) exit(2);
    service_t service = {.port = (uint16_t)port, .proxy = proxy, .https = https};
    const char *option = text(req, "fixture");
    const bool provide = strcmp(option, "no-client") != 0;
    const bool trusted = strcmp(option, "wrong-ca") != 0;
    const bool named = !strcmp(option, "named");
    if (provide && trusted && !named && strcmp(option, "valid") && strcmp(option, "wrong-name")) exit(2);
    const char *label = named ? "kmip:test" : "kmip";
    bson_t providers = BSON_INITIALIZER, kmip, tls = BSON_INITIALIZER, config;
    BSON_APPEND_DOCUMENT_BEGIN(&providers, label, &kmip);
    BSON_APPEND_UTF8(&kmip, "endpoint", KMS_ADDRESS);
    bson_append_document_end(&providers, &kmip);
    BSON_APPEND_DOCUMENT_BEGIN(&tls, label, &config);
    BSON_APPEND_UTF8(&config, "tlsCAFile", trusted ? "service/ca.pem" : "other/ca.pem");
    if (provide) BSON_APPEND_UTF8(&config, "tlsCertificateKeyFile", "service/client.pem");
    bson_append_document_end(&tls, &config);
    mongoc_kms_connect_callback_t *cb = mongoc_kms_connect_callback_new_with_user_data(local_kmip, &service);
    mongoc_client_encryption_opts_t *opts = mongoc_client_encryption_opts_new();
    mongoc_client_encryption_opts_set_keyvault_client(opts, client);
    mongoc_client_encryption_opts_set_keyvault_namespace(opts, "fixture", "keys");
    mongoc_client_encryption_opts_set_kms_providers(opts, &providers);
    mongoc_client_encryption_opts_set_tls_opts(opts, &tls);
    mongoc_client_encryption_opts_set_kms_connect_callback(opts, cb);
    mongoc_kms_connect_callback_destroy(cb);
    bson_error_t error = {0};
    mongoc_client_encryption_t *enc = mongoc_client_encryption_new(opts, &error);
    mongoc_client_encryption_opts_destroy(opts);
    if (!enc) exit(2);
    mongoc_client_encryption_datakey_opts_t *key_opts = mongoc_client_encryption_datakey_opts_new();
    bson_value_t id = {0};
    bool ok = mongoc_client_encryption_create_datakey(enc, label, key_opts, &id, &error);
    BSON_APPEND_BOOL(out, "success", ok);
    BSON_APPEND_BOOL(out, "error", !ok && error.code > 0);
    BSON_APPEND_INT32(out, "callbacks", service.calls);
    BSON_APPEND_INT32(out, "streams", service.delivered);
    bson_value_destroy(&id);
    mongoc_client_encryption_datakey_opts_destroy(key_opts);
    mongoc_client_encryption_destroy(enc);
    bson_destroy(&providers);
    bson_destroy(&tls);
}
