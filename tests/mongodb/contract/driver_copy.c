/* Caller-owned streams for the whole-file GridFS operations. */
#include "driver.h"

#include <fcntl.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#define MAX_TRANSFER 65536

static bool option(const bson_t *req, const char *key) {
    bson_iter_t it;
    if (!bson_iter_init_find(&it, req, key) || !BSON_ITER_HOLDS_BOOL(&it)) exit(2);
    return bson_iter_bool(&it);
}

void destroy_caller(caller_stream_t *caller) {
    if (caller->handle) mongoc_stream_destroy(caller->handle);
    if (caller->file && fclose(caller->file)) exit(2);
    *caller = (caller_stream_t){0};
}

static bool open_caller(caller_stream_t *caller, const bson_t *req) {
    if (caller->handle || caller->file) exit(2);
    caller->source = option(req, "source");
    if (option(req, "wrongDirection")) {
        /* Reading the write end or writing the read end fails without
         * blocking. No peer, pathname or externally supplied fd is used. */
        int ends[2];
        if (pipe(ends) || close(ends[caller->source ? 0 : 1])) exit(2);
        caller->descriptor = ends[caller->source ? 1 : 0];
    } else {
        caller->file = tmpfile();
        if (!caller->file) exit(2);
        if (caller->source) {
            bson_iter_t it;
            bson_subtype_t subtype;
            const uint8_t *data;
            uint32_t len;
            if (!bson_iter_init_find(&it, req, "data") || !BSON_ITER_HOLDS_BINARY(&it)) exit(2);
            bson_iter_binary(&it, &subtype, &len, &data);
            if (subtype != BSON_SUBTYPE_BINARY || len > MAX_TRANSFER ||
                (len && fwrite(data, 1, len, caller->file) != len)) exit(2);
        }
        if (fflush(caller->file) || fseek(caller->file, 0, SEEK_SET)) exit(2);
        caller->descriptor = dup(fileno(caller->file));
        if (caller->descriptor < 0) exit(2);
    }
    caller->handle = mongoc_stream_file_new(caller->descriptor);
    if (!caller->handle && close(caller->descriptor)) exit(2);
    return caller->handle != NULL;
}

static void inspect_destination(FILE *file, bson_t *out) {
    /* Read through our retained file after libmongoc releases its duplicate. */
    uint8_t data[MAX_TRANSFER];
    if (fseek(file, 0, SEEK_END)) exit(2);
    long length = ftell(file);
    if (length < 0 || length > MAX_TRANSFER || fseek(file, 0, SEEK_SET)) exit(2);
    if (fread(data, 1, (size_t)length, file) != (size_t)length) exit(2);
    BSON_APPEND_INT64(out, "count", length);
    BSON_APPEND_BINARY(out, "data", BSON_SUBTYPE_BINARY, data, (uint32_t)length);
}

static const bson_value_t *explicit_id(const bson_t *req, bson_iter_t *it) {
    if (!bson_iter_init_find(it, req, "id") || !BSON_ITER_HOLDS_OID(it)) exit(2);
    return bson_iter_value(it);
}

static bool upload(grid_state_t *grid, const bson_t *req, bson_t *out, bson_error_t *err, bool generate) {
    bson_t opts;
    bool ok;
    subdoc(req, "opts", &opts);
    const char *filename = text(req, "filename");
    if (generate) {
        if (grid->generated_id.value_type != BSON_TYPE_EOD || bson_has_field(req, "id")) exit(2);
        ok = mongoc_gridfs_bucket_upload_from_stream(grid->bucket, filename, grid->caller.handle, &opts,
                                                    &grid->generated_id, err);
        if (ok) BSON_APPEND_VALUE(out, "id", &grid->generated_id);
    } else {
        bson_iter_t id;
        ok = mongoc_gridfs_bucket_upload_from_stream_with_id(grid->bucket, explicit_id(req, &id),
                                                            filename, grid->caller.handle, &opts, err);
    }
    bson_destroy(&opts);
    return ok;
}

bool invoke_copy(grid_state_t *grid, const bson_t *req, bson_t *out, bson_error_t *err) {
    const char *api = text(req, "api");
    caller_stream_t *c = &grid->caller;
    if (!strcmp(api, "mongoc_stream_file_new")) return open_caller(c, req);
    if (!c->handle) exit(2);
    if (!strcmp(api, "mongoc_stream_file_get_fd")) {
        int current = mongoc_stream_file_get_fd((mongoc_stream_file_t *)c->handle);
        BSON_APPEND_BOOL(out, "original", current == c->descriptor);
        BSON_APPEND_BOOL(out, "open", fcntl(c->descriptor, F_GETFD) >= 0);
        BSON_APPEND_BOOL(out, "invalidated", current == -1);
        return true;
    }
    if (c->source && !strcmp(api, "mongoc_gridfs_bucket_upload_from_stream"))
        return upload(grid, req, out, err, true);
    if (c->source && !strcmp(api, "mongoc_gridfs_bucket_upload_from_stream_with_id"))
        return upload(grid, req, out, err, false);
    if (!c->source && !strcmp(api, "mongoc_gridfs_bucket_download_to_stream")) {
        bson_iter_t it;
        const bson_value_t *id;
        if (bson_has_field(req, "useGenerated")) {
            if (!option(req, "useGenerated") || bson_has_field(req, "id") ||
                grid->generated_id.value_type != BSON_TYPE_OID) exit(2);
            id = &grid->generated_id;
        } else {
            id = explicit_id(req, &it);
        }
        return mongoc_gridfs_bucket_download_to_stream(grid->bucket, id, c->handle, err);
    }
    if (!option(req, "callerFile")) exit(2);
    if (c->source && !strcmp(api, "mongoc_stream_read")) {
        bson_iter_t it;
        if (!bson_iter_init_find(&it, req, "size") || !BSON_ITER_HOLDS_INT32(&it) ||
            bson_iter_int32(&it) != 1) exit(2);
        uint8_t byte = 0;
        ssize_t n = mongoc_stream_read(c->handle, &byte, 1, 1, 0);
        BSON_APPEND_INT64(out, "count", n);
        if (n < 0 || n > 1) return false;
        BSON_APPEND_BINARY(out, "data", BSON_SUBTYPE_BINARY, &byte, (uint32_t)n);
        return true;
    }
    if (!strcmp(api, "mongoc_stream_flush") && !c->source && c->file) {
        int status = mongoc_stream_flush(c->handle);
        BSON_APPEND_INT32(out, "status", status);
        return status == 0;
    }
    if (!strcmp(api, "mongoc_stream_close")) {
        int status = mongoc_stream_close(c->handle);
        BSON_APPEND_INT32(out, "status", status);
        return status == 0;
    }
    if (!strcmp(api, "mongoc_stream_destroy")) {
        mongoc_stream_destroy(c->handle);
        c->handle = NULL;
        if (!c->source && c->file) inspect_destination(c->file, out);
        destroy_caller(c);
        return true;
    }
    exit(2);
}
