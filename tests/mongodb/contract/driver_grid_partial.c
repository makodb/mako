/* Bounded application streams for the public GridFS copy helpers. The
 * callbacks own only local bytes, with no database or adapter state. */
#include "driver.h"

#include <errno.h>
#include <stdlib.h>
#include <string.h>

typedef struct {
    mongoc_stream_t stream;
    uint8_t bytes[2048];
    size_t used, limit, offset, offered, accepted_before, take;
    const uint8_t *source;
    bool closed, destroyed, error, shortened;
} transfer_t;

static int BSON_CALL close_stream(mongoc_stream_t *stream) {
    ((transfer_t *)stream)->closed = true;
    return 0;
}

static void BSON_CALL destroy_stream(mongoc_stream_t *stream) {
    ((transfer_t *)stream)->destroyed = true;
}

static ssize_t fail_io(transfer_t *t) {
    t->error = true;
    errno = EIO;
    return -1;
}

static ssize_t BSON_CALL read_prefix(mongoc_stream_t *stream, mongoc_iovec_t *iov, size_t n,
                                     size_t minimum, int32_t timeout) {
    transfer_t *t = (transfer_t *)stream;
    (void)timeout;
    if (!t->source || n != 1 || minimum != 1 || !iov[0].iov_len) exit(2);
    if (t->closed || t->destroyed || t->used == t->limit) return fail_io(t);
    size_t left = t->limit - t->used;
    size_t count = left < iov[0].iov_len ? left : iov[0].iov_len;
    memcpy(iov[0].iov_base, t->source + t->used, count);
    memcpy(t->bytes + t->used, iov[0].iov_base, count);
    t->used += count;
    return (ssize_t)count;
}

static ssize_t BSON_CALL accept_bytes(mongoc_stream_t *stream, mongoc_iovec_t *iov, size_t n,
                                      int32_t timeout) {
    transfer_t *t = (transfer_t *)stream;
    (void)timeout;
    if (t->source || n != 1 || !iov[0].iov_len) exit(2);
    if (t->closed || t->destroyed || t->used == t->limit) return fail_io(t);
    size_t count = iov[0].iov_len;
    if (!t->offered && t->used == t->offset) {
        t->accepted_before = t->used;
        t->offered = count;
        if (t->take && t->take < count) {
            t->shortened = true;
            count = t->take;
        }
    }
    if (count > t->limit - t->used) return fail_io(t);
    memcpy(t->bytes + t->used, iov[0].iov_base, count);
    t->used += count;
    return (ssize_t)count;
}

bool invoke_partial(grid_state_t *grid, const bson_t *req, bson_t *out, bson_error_t *err) {
    transfer_t t = {0};
    t.stream.destroy = destroy_stream;
    t.stream.close = close_stream;
    t.stream.readv = read_prefix;
    t.stream.writev = accept_bytes;
    const char *api = text(req, "api");
    bson_iter_t key, it;
    if (!bson_iter_init_find(&key, req, "id") || !BSON_ITER_HOLDS_OID(&key)) exit(2);
    const bson_value_t *id = bson_iter_value(&key);
    bool ok;
    if (bson_has_field(req, "writeOffset") || bson_has_field(req, "writeCount")) {
        if (strcmp(api, "mongoc_gridfs_bucket_download_to_stream") ||
            bson_has_field(req, "firstWrite") || bson_has_field(req, "destinationLimit") ||
            bson_has_field(req, "sourcePrefix") || !bson_iter_init_find(&it, req, "writeOffset") ||
            !BSON_ITER_HOLDS_INT32(&it)) exit(2);
        int32_t offset = bson_iter_int32(&it);
        if (offset < 0 || offset % 256 || (size_t)offset >= sizeof t.bytes ||
            !bson_iter_init_find(&it, req, "writeCount") || !BSON_ITER_HOLDS_INT32(&it)) exit(2);
        int32_t count = bson_iter_int32(&it);
        if (count < 0 || count >= 256) exit(2);
        t.offset = (size_t)offset;
        t.take = (size_t)count;
        t.limit = sizeof t.bytes;
        ok = mongoc_gridfs_bucket_download_to_stream(grid->bucket, id, &t.stream, err);
        if (t.offered) {
            BSON_APPEND_INT64(out, "offered", (int64_t)t.offered);
            BSON_APPEND_INT64(out, "offset", (int64_t)t.accepted_before);
        }
    } else if (bson_iter_init_find(&it, req, "sourcePrefix")) {
        if (strcmp(api, "mongoc_gridfs_bucket_upload_from_stream_with_id") ||
            !BSON_ITER_HOLDS_BINARY(&it) || bson_has_field(req, "firstWrite") ||
            bson_has_field(req, "destinationLimit")) exit(2);
        bson_subtype_t subtype;
        uint32_t length;
        bson_iter_binary(&it, &subtype, &length, &t.source);
        if (subtype != BSON_SUBTYPE_BINARY || !length || length > sizeof t.bytes) exit(2);
        t.limit = length;
        bson_t opts;
        subdoc(req, "opts", &opts);
        ok = mongoc_gridfs_bucket_upload_from_stream_with_id(
            grid->bucket, id, text(req, "filename"), &t.stream, &opts, err);
        bson_destroy(&opts);
    } else {
        if (strcmp(api, "mongoc_gridfs_bucket_download_to_stream")) exit(2);
        bool short_write = bson_has_field(req, "firstWrite");
        if (short_write == bson_has_field(req, "destinationLimit") ||
            !bson_iter_init_find(&it, req, short_write ? "firstWrite" : "destinationLimit") ||
            !BSON_ITER_HOLDS_INT32(&it)) exit(2);
        int32_t count = bson_iter_int32(&it);
        if (short_write) {
            if (count < 0 || count >= 256) exit(2);
            t.take = (size_t)count;
            t.limit = sizeof t.bytes;
        } else {
            if (count <= 0 || count % 256 || (size_t)count > sizeof t.bytes) exit(2);
            t.limit = (size_t)count;
        }
        ok = mongoc_gridfs_bucket_download_to_stream(grid->bucket, id, &t.stream, err);
    }
    BSON_APPEND_INT64(out, "count", (int64_t)t.used);
    BSON_APPEND_BINARY(out, "data", BSON_SUBTYPE_BINARY, t.bytes, (uint32_t)t.used);
    BSON_APPEND_BOOL(out, "closed", t.closed);
    BSON_APPEND_BOOL(out, "destroyed", t.destroyed);
    BSON_APPEND_BOOL(out, "ioError", t.error);
    BSON_APPEND_BOOL(out, "shortWrite", t.shortened);
    return ok;
}
