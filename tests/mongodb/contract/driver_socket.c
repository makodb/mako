/* A disposable IPv4 TCP pair. The driver owns all handles. The only
 * destination is the loopback endpoint allocated by our own listener. */
#include "driver.h"

#include <arpa/inet.h>
#include <errno.h>
#include <netdb.h>
#include <poll.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

typedef struct {
    mongoc_socket_t *socket;
    mongoc_stream_t *stream;
} endpoint_t;

typedef struct {
    endpoint_t listener, client, server;
    struct sockaddr_in address;
} pair_t;

static int32_t bounded(const bson_t *req, const char *name, int32_t max) {
    bson_iter_t iter;
    if (!bson_iter_init_find(&iter, req, name) || !BSON_ITER_HOLDS_INT32(&iter)) exit(2);
    int32_t value = bson_iter_int32(&iter);
    if (value < 0 || value > max) exit(2);
    return value;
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
        if (!strcmp(api, "mongoc_stream_socket_get_socket")) {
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
        pair->server.socket = mongoc_socket_accept(s, deadline(bounded(req, "waitMS", 2000)));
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

int driver_socket_main(void) {
    pair_t pair = {0};
    bson_reader_t *reader = bson_reader_new_from_fd(STDIN_FILENO, false);
    const bson_t *req;
    bool eof = false;
    while ((req = bson_reader_read(reader, &eof))) {
        bson_t result = BSON_INITIALIZER;
        bson_t empty = BSON_INITIALIZER;
        socket_call(&pair, req, &result);
        BSON_APPEND_ARRAY(&result, "events", &empty);
        if (fwrite(bson_get_data(&result), 1, result.len, stdout) != result.len) exit(2);
        bson_destroy(&empty);
        bson_destroy(&result);
    }
    bson_reader_destroy(reader);
    if (pair.listener.socket || pair.client.socket || pair.server.socket) return 2;
    return eof && !fflush(stdout) ? 0 : 2;
}
