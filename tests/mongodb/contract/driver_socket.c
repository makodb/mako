/* A disposable IPv4 TCP pair. The driver owns all handles. The only
 * destination is the loopback endpoint allocated by our own listener. */
#include "driver.h"

#include <arpa/inet.h>
#include <errno.h>
#include <netdb.h>
#include <poll.h>
#include <pthread.h>
#include <signal.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

typedef struct {
    mongoc_socket_t *socket;
    mongoc_stream_t *stream;
    mongoc_stream_t *tls, *root;
    mongoc_ssl_opt_t options;
    const char *host;
    bool defaults, connected;
} endpoint_t;

typedef struct {
    endpoint_t listener, client, server;
    struct sockaddr_in address;
    bool tls;
} pair_t;

static int32_t bounded(const bson_t *req, const char *name, int32_t max) {
    bson_iter_t iter;
    if (!bson_iter_init_find(&iter, req, name) || !BSON_ITER_HOLDS_INT32(&iter)) exit(2);
    int32_t value = bson_iter_int32(&iter);
    if (value < 0 || value > max) exit(2);
    return value;
}

/* A mismatched epoch unit can produce an unbounded poll after narrowing
 * to int on a long-running host. Never count an interruption as expiry. */
static volatile sig_atomic_t accept_interrupted;

static void interrupt_accept(int signal_number) {
    (void)signal_number;
    accept_interrupted = 1;
}

static int64_t deadline(int32_t ms) {
    return ms ? bson_get_monotonic_time() + 1000LL * ms : 0;
}

static endpoint_t *select_endpoint(pair_t *pair, const char *role) {
    if (!strcmp(role, "listener")) return &pair->listener;
    if (!strcmp(role, "client")) return &pair->client;
    if (!strcmp(role, "server")) return &pair->server;
    exit(2);
}

static void check_address(const pair_t *pair) {
    if (!pair->listener.socket || pair->address.sin_family != AF_INET || !pair->address.sin_port ||
        pair->address.sin_addr.s_addr != htonl(INADDR_LOOPBACK)) exit(2);
}

static void send_bytes(endpoint_t *ep, const char *api, const bson_t *req, bson_t *out) {
    bson_iter_t iter;
    bson_subtype_t type;
    const uint8_t *data;
    uint32_t size;
    if (!bson_iter_init_find(&iter, req, "payload") || !BSON_ITER_HOLDS_BINARY(&iter)) exit(2);
    bson_iter_binary(&iter, &type, &size, &data);
    if (!size || size > 64 || type != BSON_SUBTYPE_BINARY) exit(2);
    size_t split = (size_t)bounded(req, "split", (int32_t)size - 1);
    ssize_t sent;
    if (!strcmp(api, "mongoc_socket_send")) {
        if (split || ep->stream) exit(2);
        sent = mongoc_socket_send(ep->socket, data, size, deadline(2000));
    } else {
        if (!split) exit(2);
        mongoc_iovec_t iov[2] = {{(void *)data, split}, {(void *)(data + split), size - split}};
        if (!strcmp(api, "mongoc_stream_writev") && ep->stream) {
            sent = mongoc_stream_writev(ep->stream, iov, 2, 2000);
        } else if (!strcmp(api, "mongoc_socket_sendv") && !ep->stream) {
            sent = mongoc_socket_sendv(ep->socket, iov, 2, deadline(2000));
        } else exit(2);
    }
    BSON_APPEND_INT32(out, "value", (int32_t)sent);
}

static void receive_bytes(endpoint_t *ep, const bson_t *req, bson_t *out) {
    uint8_t data[64] = {0};
    int32_t wait = bounded(req, "waitMS", 2000);
    ssize_t count;
    if (ep->stream) {
        int32_t size = bounded(req, "size", sizeof data);
        int32_t split = bounded(req, "split", size - 1);
        if (!split) exit(2);
        mongoc_iovec_t iov[2] = {{data, (size_t)split}, {data + split, (size_t)(size - split)}};
        count = mongoc_stream_readv(ep->stream, iov, 2, (size_t)size, wait);
    } else {
        count = mongoc_socket_recv(ep->socket, data, 1, 0, deadline(wait));
    }
    if (count > (ssize_t)sizeof data) exit(2);
    BSON_APPEND_INT32(out, "value", (int32_t)count);
    if (count >= 0) BSON_APPEND_BINARY(out, "data", BSON_SUBTYPE_BINARY, data, (uint32_t)count);
}

static const char *verification_name(const char *fixture) {
    if (!strcmp(fixture, "dns")) return "localhost";
    if (!strcmp(fixture, "ip")) return "127.0.0.1";
    if (!strcmp(fixture, "wrong_dns")) return "mismatch.invalid";
    if (!strcmp(fixture, "wrong_ip")) return "127.0.0.2";
    exit(2);
}

static void handshake_result(bson_t *out, bool ok, const bson_error_t *err) {
    BSON_APPEND_BOOL(out, "value", ok);
    if (err->code || err->domain) {
        bson_t detail;
        BSON_APPEND_DOCUMENT_BEGIN(out, "error", &detail);
        BSON_APPEND_BOOL(&detail, "streamSocket",
                         err->domain == MONGOC_ERROR_STREAM && err->code == MONGOC_ERROR_STREAM_SOCKET);
        BSON_APPEND_UTF8(&detail, "message", err->message);
        bson_append_document_end(out, &detail);
    }
}

static bool tls_control(pair_t *pair, endpoint_t *ep, const char *api, const bson_t *req, bson_t *out) {
    bool client = ep == &pair->client;
    if (ep == &pair->listener) exit(2);
    if (!strcmp(api, "mongoc_ssl_opt_get_default") && !ep->defaults) {
        const mongoc_ssl_opt_t *defaults = mongoc_ssl_opt_get_default();
        if (defaults) {
            ep->options = *defaults;
            ep->defaults = true;
        }
        BSON_APPEND_BOOL(out, "value", defaults && !defaults->weak_cert_validation &&
                         !defaults->allow_invalid_hostname);
    } else if (!strcmp(api, "mongoc_stream_tls_new_with_hostname") && !ep->tls && ep->defaults) {
        ep->options.ca_file = "ca.pem";
        ep->options.pem_file = client ? "client.pem" : "server.pem";
        ep->host = "localhost";
        if (client) {
            bson_iter_t flag;
            if (!bson_iter_init_find(&flag, req, "untrusted") || !BSON_ITER_HOLDS_BOOL(&flag)) exit(2);
            if (bson_iter_bool(&flag)) ep->options.ca_file = "other/ca.pem";
            ep->host = verification_name(text(req, "name"));
        }
        ep->tls = mongoc_stream_tls_new_with_hostname(ep->stream, client ? ep->host : NULL, &ep->options, client);
        if (ep->tls) {
            ep->root = ep->stream;
            ep->stream = ep->tls;
        }
        BSON_APPEND_BOOL(out, "value", ep->tls && (!client || (!ep->options.weak_cert_validation &&
                                                               !ep->options.allow_invalid_hostname)));
    } else if (!ep->tls) {
        return false;
    } else if (!strcmp(api, "mongoc_stream_get_tls_stream")) {
        BSON_APPEND_BOOL(out, "value", mongoc_stream_get_tls_stream(ep->stream) == ep->tls);
    } else if (!strcmp(api, "mongoc_stream_get_base_stream")) {
        mongoc_stream_t *base = mongoc_stream_get_base_stream(ep->stream);
        BSON_APPEND_BOOL(out, "value", base == (ep->tls == ep->stream ? ep->root : ep->tls) &&
                         mongoc_stream_get_base_stream(ep->tls) == ep->root &&
                         mongoc_stream_get_base_stream(ep->root) == ep->root);
    } else if (!strcmp(api, "mongoc_stream_buffered_new") && ep->tls == ep->stream && ep->connected) {
        mongoc_stream_t *buffered = mongoc_stream_buffered_new(ep->stream, 64);
        if (buffered) ep->stream = buffered;
        BSON_APPEND_BOOL(out, "value", buffered != NULL);
    } else if (!strcmp(api, "mongoc_stream_tls_handshake") && client && !ep->connected && ep->tls == ep->stream) {
        int events = 0;
        bson_error_t error = {0};
        bool ok = mongoc_stream_tls_handshake(ep->tls, ep->host, bounded(req, "waitMS", 0), &events, &error);
        handshake_result(out, ok, &error);
        BSON_APPEND_BOOL(out, "wantsIO", events == POLLIN || events == POLLOUT);
    } else {
        return false;
    }
    return true;
}

typedef struct {
    endpoint_t *side;
    int32_t wait_ms;
    bson_error_t error;
    int32_t sni_count;
    const char *sni_host;
} handshake_t;

static _Thread_local handshake_t *active_handshake;

/* This release's OpenSSL mock-server callback logs SSL_get_servername.
 * Keep only the two registered names, never an arbitrary debug message. */
static void observe_sni(mongoc_log_level_t level, const char *domain, const char *message, void *server) {
    (void) domain;
    handshake_t *job = active_handshake;
    if (!job || job->side != server || level != MONGOC_LOG_LEVEL_DEBUG || strncmp(message, "Got SNI: '", 10))
        return;
    if (job->sni_count < 2) job->sni_count++;
    if (!strcmp(message, "Got SNI: 'localhost'")) job->sni_host = "localhost";
    if (!strcmp(message, "Got SNI: '127.0.0.1'")) job->sni_host = "127.0.0.1";
}

static void *block_handshake(void *arg) {
    handshake_t *job = arg;
    endpoint_t *ep = job->side;
    active_handshake = job;
    ep->connected = mongoc_stream_tls_handshake_block(ep->tls, ep->host, job->wait_ms, &job->error);
    active_handshake = NULL;
    return NULL;
}

static handshake_t handshake(pair_t *pair, const bson_t *req) {
    if (!req || strcmp(text(req, "api"), "mongoc_stream_tls_handshake_block")) exit(2);
    endpoint_t *ep = select_endpoint(pair, text(req, "role"));
    if (!ep->tls || ep->tls != ep->stream || ep->connected) exit(2);
    int32_t wait = bounded(req, "waitMS", 3000);
    if (!wait) exit(2);
    return (handshake_t){.side = ep, .wait_ms = wait};
}

static void socket_call(pair_t *pair, const bson_t *req, bson_t *out) {
    const char *api = text(req, "api");
    endpoint_t *ep = select_endpoint(pair, text(req, "role"));
    mongoc_socket_t *s = ep->socket;
    mongoc_stream_t *st = ep->stream;
    int enabled = 1;
    if (!strcmp(api, "mongoc_socket_new") && !s && ep != &pair->server) {
        ep->socket = mongoc_socket_new(AF_INET, SOCK_STREAM, 0);
        BSON_APPEND_BOOL(out, "value", ep->socket != NULL);
    } else if (!s) {
        exit(2);
    } else if (!strcmp(api, "mongoc_socket_poll")) {
        mongoc_socket_poll_t fd = {.socket = s, .events = POLLIN};
        ssize_t n = mongoc_socket_poll(&fd, 1, bounded(req, "waitMS", 2000));
        BSON_APPEND_INT32(out, "value", (n == 1 && !(fd.revents & POLLIN)) ? -1 : (int32_t)n);
    } else if (st) {
        if (pair->tls && tls_control(pair, ep, api, req, out)) return;
        if (pair->tls && (!ep->connected || !pair->client.connected || !pair->server.connected) &&
            (!strcmp(api, "mongoc_stream_readv") || !strcmp(api, "mongoc_stream_writev"))) exit(2);
        if (!strcmp(api, "mongoc_stream_socket_get_socket") && !ep->tls) {
            BSON_APPEND_BOOL(out, "value", mongoc_stream_socket_get_socket((mongoc_stream_socket_t *)st) == s);
        } else if (!strcmp(api, "mongoc_stream_setsockopt")) {
            int r = mongoc_stream_setsockopt(st, SOL_SOCKET, SO_KEEPALIVE, &enabled, sizeof enabled);
            BSON_APPEND_INT32(out, "value", r);
        } else if (!strcmp(api, "mongoc_stream_readv")) {
            receive_bytes(ep, req, out);
        } else if (!strcmp(api, "mongoc_stream_writev")) {
            send_bytes(ep, api, req, out);
        } else if (!strcmp(api, "mongoc_stream_timed_out")) {
            BSON_APPEND_BOOL(out, "value", mongoc_stream_timed_out(st));
        } else if (!strcmp(api, "mongoc_stream_should_retry")) {
            BSON_APPEND_BOOL(out, "value", mongoc_stream_should_retry(st));
        } else if (!strcmp(api, "mongoc_stream_check_closed")) {
            BSON_APPEND_BOOL(out, "value", mongoc_stream_check_closed(st));
        } else if (!strcmp(api, "mongoc_stream_close")) {
            BSON_APPEND_INT32(out, "value", mongoc_stream_close(st));
        } else if (!strcmp(api, "mongoc_stream_destroy")) {
            mongoc_stream_destroy(st);
            *ep = (endpoint_t){0};
            BSON_APPEND_BOOL(out, "value", true);
        } else exit(2);
    } else if (!strcmp(api, "mongoc_socket_bind") && ep == &pair->listener) {
        struct sockaddr_in addr = {.sin_family = AF_INET, .sin_addr.s_addr = htonl(INADDR_LOOPBACK)};
        BSON_APPEND_INT32(out, "value", mongoc_socket_bind(s, (struct sockaddr *)&addr, sizeof addr));
    } else if (!strcmp(api, "mongoc_socket_getsockname") && ep == &pair->listener) {
        mongoc_socklen_t size = sizeof pair->address;
        int r = mongoc_socket_getsockname(s, (struct sockaddr *)&pair->address, &size);
        if (!r) check_address(pair);
        BSON_APPEND_BOOL(out, "value", !r && size == sizeof pair->address);
    } else if (!strcmp(api, "mongoc_socket_inet_ntop")) {
        check_address(pair);
        struct addrinfo info = {.ai_family = AF_INET, .ai_addr = (struct sockaddr *)&pair->address,
                                .ai_addrlen = sizeof pair->address};
        char buffer[64] = {0};
        mongoc_socket_inet_ntop(&info, buffer, sizeof buffer);
        BSON_APPEND_UTF8(out, "value", buffer);
    } else if (!strcmp(api, "mongoc_socket_listen") && ep == &pair->listener) {
        BSON_APPEND_INT32(out, "value", mongoc_socket_listen(s, 1));
    } else if (!strcmp(api, "mongoc_socket_accept") && ep == &pair->listener && !pair->server.socket) {
        int32_t wait = bounded(req, "waitMS", 2000);
        if (bson_has_field(req, "deadlineUnit")) {
            const char *unit = text(req, "deadlineUnit");
            if (!wait || pair->client.socket || pair->tls || (strcmp(unit, "ms") && strcmp(unit, "us"))) exit(2);
            struct sigaction guard = {0}, prior;
            guard.sa_handler = interrupt_accept;
            sigemptyset(&guard.sa_mask);
            if (wait != 120 || sigaction(SIGALRM, &guard, &prior) != 0) exit(2);
            accept_interrupted = 0;
            if (alarm(1) != 0) exit(2);
            int64_t start = bson_get_monotonic_time();
            int64_t expiry = !strcmp(unit, "us") ? start + 1000LL * wait : start / 1000 + wait;
            pair->server.socket = mongoc_socket_accept(s, expiry);
            int64_t end = bson_get_monotonic_time();
            alarm(0);
            if (sigaction(SIGALRM, &prior, NULL) != 0 || end < start) exit(2);
            BSON_APPEND_BOOL(out, "guardExpired", accept_interrupted != 0);
            BSON_APPEND_INT64(out, "elapsedMS", (end - start) / 1000);
        } else {
            pair->server.socket = mongoc_socket_accept(s, deadline(wait));
        }
        BSON_APPEND_BOOL(out, "value", pair->server.socket != NULL);
    } else if (!strcmp(api, "mongoc_socket_connect") && ep == &pair->client) {
        check_address(pair);
        int r = mongoc_socket_connect(s, (struct sockaddr *)&pair->address, sizeof pair->address, deadline(2000));
        BSON_APPEND_INT32(out, "value", r);
    } else if (!strcmp(api, "mongoc_socket_getnameinfo")) {
        char *name = mongoc_socket_getnameinfo(s);
        if (name) BSON_APPEND_UTF8(out, "value", name);
        bson_free(name);
    } else if (!strcmp(api, "mongoc_socket_setsockopt")) {
        int r = mongoc_socket_setsockopt(s, SOL_SOCKET, SO_REUSEADDR, &enabled, sizeof enabled);
        BSON_APPEND_INT32(out, "value", r);
    } else if (!strcmp(api, "mongoc_socket_send") || !strcmp(api, "mongoc_socket_sendv")) {
        send_bytes(ep, api, req, out);
    } else if (!strcmp(api, "mongoc_socket_recv")) {
        receive_bytes(ep, req, out);
    } else if (!strcmp(api, "mongoc_socket_errno")) {
        int e = mongoc_socket_errno(s);
        BSON_APPEND_UTF8(out, "value", !e ? "none" : e == ETIMEDOUT ? "ETIMEDOUT" : e == EAGAIN ? "EAGAIN" : "other");
    } else if (!strcmp(api, "mongoc_socket_check_closed")) {
        BSON_APPEND_BOOL(out, "value", mongoc_socket_check_closed(s));
    } else if (!strcmp(api, "mongoc_stream_socket_new")) {
        ep->stream = mongoc_stream_socket_new(s);
        BSON_APPEND_BOOL(out, "value", ep->stream != NULL);
    } else if (!strcmp(api, "mongoc_socket_close")) {
        BSON_APPEND_INT32(out, "value", mongoc_socket_close(s));
    } else if (!strcmp(api, "mongoc_socket_destroy")) {
        mongoc_socket_destroy(s);
        *ep = (endpoint_t){0};
        BSON_APPEND_BOOL(out, "value", true);
    } else exit(2);
}

static void write_result(bson_t *result) {
    bson_t empty = BSON_INITIALIZER;
    BSON_APPEND_ARRAY(result, "events", &empty);
    if (fwrite(bson_get_data(result), 1, result->len, stdout) != result->len) exit(2);
    bson_destroy(&empty);
    bson_destroy(result);
}

static void write_handshake(handshake_t *job) {
    bson_t result = BSON_INITIALIZER;
    handshake_result(&result, job->side->connected, &job->error);
    if (job->sni_count) BSON_APPEND_INT32(&result, "sniCount", job->sni_count);
    if (job->sni_host) BSON_APPEND_UTF8(&result, "sniHost", job->sni_host);
    write_result(&result);
}

int driver_socket_main(bool tls) {
    pair_t pair = {.tls = tls};
    if (tls) mongoc_log_set_handler(observe_sni, &pair.server);
    bson_reader_t *reader = bson_reader_new_from_fd(STDIN_FILENO, false);
    const bson_t *req;
    bool eof = false;
    while ((req = bson_reader_read(reader, &eof))) {
        if (tls && !strcmp(text(req, "api"), "mongoc_stream_tls_handshake_block")) {
            handshake_t first = handshake(&pair, req);
            if (first.side == &pair.server) {
                /* Read both calls before launching. The BSON reader reuses
                 * its buffer. Each thread owns one endpoint until the join. */
                handshake_t second = handshake(&pair, bson_reader_read(reader, &eof));
                pthread_t thread;
                if (second.side != &pair.client || pthread_create(&thread, NULL, block_handshake, &first)) exit(2);
                block_handshake(&second);
                if (pthread_join(thread, NULL)) exit(2);
                write_handshake(&first);
                write_handshake(&second);
            } else {
                block_handshake(&first);
                write_handshake(&first);
            }
            continue;
        }
        bson_t result = BSON_INITIALIZER;
        socket_call(&pair, req, &result);
        write_result(&result);
    }
    bson_reader_destroy(reader);
    if (tls) mongoc_log_set_handler(NULL, NULL);
    if (pair.listener.socket || pair.client.socket || pair.server.socket) return 2;
    return eof && !fflush(stdout) ? 0 : 2;
}
