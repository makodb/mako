/* Only invoked inside a private loopback DNS deployment. Link to the
 * unmodified resource record resolver and run one published client. */
#include "dns_driver.h"
#include <time.h>

static int32_t integer(const bson_t *doc, const char *key) {
    bson_iter_t it;
    if (!bson_iter_init_find(&it, doc, key) || !BSON_ITER_HOLDS_INT32(&it)) exit(2);
    return bson_iter_int32(&it);
}

static bool flag(const bson_t *doc, const char *key) {
    bson_iter_t it;
    if (!bson_iter_init_find(&it, doc, key) || !BSON_ITER_HOLDS_BOOL(&it)) exit(2);
    return bson_iter_bool(&it);
}

static void observe(mongoc_client_t *client, const bson_t *request, bson_t *out) {
    bool ping = flag(request, "ping");
    BSON_APPEND_BOOL(out, "pinged", ping);
    if (ping) {
        bson_t cmd = BSON_INITIALIZER, reply;
        bson_error_t error = {0};
        BSON_APPEND_INT32(&cmd, "ping", 1);
        bool ok = mongoc_client_command_simple(client, "admin", &cmd, NULL, &reply, &error);
        BSON_APPEND_BOOL(out, "ok", ok);
        if (!ok) {
            BSON_APPEND_INT32(out, "domain", error.domain);
            BSON_APPEND_INT32(out, "code", error.code);
        }
        bson_destroy(&reply);
        bson_destroy(&cmd);
        if (!ok) return;
    }
    const int32_t count = integer(request, "waitFor");
    if (count <= 0) return;
    const int64_t deadline = bson_get_monotonic_time() + 5000000;
    size_t n;
    mongoc_server_description_t **servers;
    while (true) {
        servers = mongoc_client_get_server_descriptions(client, &n);
        if (n >= (size_t)count || bson_get_monotonic_time() >= deadline) break;
        mongoc_server_descriptions_destroy_all(servers, n);
        struct timespec delay = {0, 20000000};
        nanosleep(&delay, NULL);
    }
    bson_t hosts = BSON_INITIALIZER;
    for (size_t i = 0; i < n; ++i) {
        const mongoc_host_list_t *host = mongoc_server_description_host(servers[i]);
        push(&hosts, (uint32_t)i, host->host_and_port);
    }
    BSON_APPEND_ARRAY(out, "hosts", &hosts);
    bson_destroy(&hosts);
    mongoc_server_descriptions_destroy_all(servers, n);
}

int main(int argc, char **argv) {
    if (argc != 2 || strcmp(argv[1], "--fixture")) return 2;
    mongoc_init();
    mongoc_log_set_handler(NULL, NULL);
    bson_reader_t *reader = bson_reader_new_from_fd(STDIN_FILENO, false);
    bool eof = false;
    const bson_t *req = bson_reader_read(reader, &eof);
    if (!req) return 2;
    bson_error_t error = {0};
    bson_t out = BSON_INITIALIZER;
    mongoc_uri_t *uri = mongoc_uri_new_with_error(string(req, "uri"), &error);
    mongoc_client_t *client = NULL;
    mongoc_client_pool_t *pool = NULL;
    if (uri) {
        if (mongoc_uri_get_tls(uri) &&
            !mongoc_uri_set_option_as_utf8(uri, MONGOC_URI_TLSCAFILE, string(req, "ca"))) return 2;
        if (!mongoc_uri_set_option_as_int32(uri, MONGOC_URI_SERVERSELECTIONTIMEOUTMS, 5000)) return 2;
        if (flag(req, "pooled")) {
            pool = mongoc_client_pool_new_with_error(uri, &error);
            if (pool) {
                /* Capture the original seed list before starting background monitors. */
                seeds(_mongoc_client_pool_get_topology(pool), &out);
                client = mongoc_client_pool_pop(pool);
                if (!client) return 2;
            }
        } else {
            if (!mongoc_uri_set_option_as_bool(uri, MONGOC_URI_SERVERSELECTIONTRYONCE, false)) return 2;
            client = mongoc_client_new_from_uri_with_error(uri, &error);
            if (client) seeds(client->topology, &out);
        }
    }
    BSON_APPEND_BOOL(&out, "success", client != NULL);
    if (client) {
        inspect(client, req, &out);
        observe(client, req, &out);
        if (pool) mongoc_client_pool_push(pool, client);
        else mongoc_client_destroy(client);
    } else {
        BSON_APPEND_BOOL(&out, "hasError", error.code != 0);
    }
    if (pool) mongoc_client_pool_destroy(pool);
    mongoc_uri_destroy(uri);
    if (fwrite(bson_get_data(&out), 1, out.len, stdout) != out.len) return 2;
    bson_destroy(&out);
    if (bson_reader_read(reader, &eof) || !eof) return 2;
    bson_reader_destroy(reader);
    mongoc_cleanup();
    return fflush(stdout) ? 2 : 0;
}
