/* GridFS adapter. Opacity, command monitoring and byte ownership stay with libmongoc. */
#include "driver.h"

#include <stdlib.h>
#include <string.h>
#include <time.h>

/* bson_append_now_utc samples whole seconds. The monitored BSON dates use
 * milliseconds, so sample both endpoints independently at that precision. */
static void observe_date(bson_t *output, const char *key) {
    struct timespec ts;
    if (clock_gettime(CLOCK_REALTIME, &ts) ||
        !BSON_APPEND_DATE_TIME(output, key, (int64_t)ts.tv_sec * 1000 + ts.tv_nsec / 1000000)) exit(2);
}

void destroy_grid(grid_state_t *grid) {
    destroy_caller(&grid->caller);
    if (grid->generated_id.value_type != BSON_TYPE_EOD) bson_value_destroy(&grid->generated_id);
    grid->generated_id = (bson_value_t){0};
    if (grid->stream) {
        mongoc_stream_destroy(grid->stream);
        grid->stream = grid->file_base = NULL;
    }
    if (grid->file) {
        mongoc_gridfs_file_destroy(grid->file);
        grid->file = NULL;
    }
    if (grid->list) {
        mongoc_gridfs_file_list_destroy(grid->list);
        grid->list = NULL;
    }
    if (grid->legacy) {
        mongoc_gridfs_destroy(grid->legacy);
        grid->legacy = NULL;
    }
    if (grid->bucket) {
        mongoc_gridfs_bucket_destroy(grid->bucket);
        grid->bucket = NULL;
    }
}

static const bson_value_t *file_id(const bson_t *req, bson_iter_t *id) {
    if (!bson_iter_init_find(id, req, "id")) {
        exit(2);
    }
    return bson_iter_value(id);
}

static void grid_error(bson_t *output, const bson_error_t *err) {
    bson_t issue = BSON_INITIALIZER;
    const char *kind = "other";
    if (err->domain == MONGOC_ERROR_GRIDFS) {
        switch (err->code) {
        case MONGOC_ERROR_GRIDFS_BUCKET_FILE_NOT_FOUND: kind = "file"; break;
        case MONGOC_ERROR_GRIDFS_BUCKET_STREAM: kind = "stream"; break;
        case MONGOC_ERROR_GRIDFS_CHUNK_MISSING: kind = "chunk"; break;
        case MONGOC_ERROR_GRIDFS_CORRUPT: kind = "corrupt"; break;
        case MONGOC_ERROR_GRIDFS_PROTOCOL_ERROR: kind = "protocol"; break;
        }
    }
    BSON_APPEND_UTF8(&issue, "domain", err->domain == MONGOC_ERROR_GRIDFS ? "gridfs" : "other");
    BSON_APPEND_UTF8(&issue, "kind", kind);
    BSON_APPEND_UTF8(&issue, "message", err->message);
    BSON_APPEND_INT64(&issue, "code", err->code);
    BSON_APPEND_BOOL(&issue, "streamSocket", err->domain == MONGOC_ERROR_STREAM &&
                     err->code == MONGOC_ERROR_STREAM_SOCKET);
    BSON_APPEND_BOOL(&issue, "server", err->domain == MONGOC_ERROR_SERVER);
    BSON_APPEND_BOOL(&issue, "writeConcern", err->domain == MONGOC_ERROR_WRITE_CONCERN);
    BSON_APPEND_DOCUMENT(output, "error", &issue);
    bson_destroy(&issue);
}

static void lookup_file(grid_state_t *grid, const bson_t *req, bson_t *out) {
    const char *api = text(req, "api");
    bson_t filter, opts;
    bson_error_t error = {0};
    mongoc_gridfs_file_t *file;
    mongoc_gridfs_file_list_t *list = NULL;
    if (!grid->legacy || grid->file || grid->list) exit(2);
    subdoc(req, "filter", &filter);
    subdoc(req, "opts", &opts);
    if (!strcmp(api, "mongoc_gridfs_find_with_opts")) {
        list = mongoc_gridfs_find_with_opts(grid->legacy, &filter, &opts);
        if (!list) exit(2);
        file = mongoc_gridfs_file_list_next(list);
        mongoc_gridfs_file_list_error(list, &error);
    } else if (!strcmp(api, "mongoc_gridfs_find_one_with_opts")) {
        file = mongoc_gridfs_find_one_with_opts(grid->legacy, &filter, &opts, &error);
    } else {
        exit(2);
    }
    BSON_APPEND_BOOL(out, "success", file && !error.domain);
    if (error.domain) command_issue(out, &error);
    if (file) {
        BSON_APPEND_VALUE(out, "id", mongoc_gridfs_file_get_id(file));
        mongoc_gridfs_file_destroy(file);
    }
    if (list) mongoc_gridfs_file_list_destroy(list);
    bson_destroy(&opts);
    bson_destroy(&filter);
}

static void invoke_grid_file(mongoc_client_t *client, grid_state_t *grid, const bson_t *req, bson_t *output) {
    if (bson_has_field(req, "sessionLookup")) {
        lookup_file(grid, req, output);
        return;
    }
    const char *api = text(req, "api");
    bson_error_t err = {0};
    bool ok = false;
    if (!strcmp(api, "mongoc_client_get_gridfs") && !grid->legacy && !grid->bucket) {
        grid->legacy = mongoc_client_get_gridfs(client, "contract", text(req, "prefix"), &err);
        ok = grid->legacy != NULL;
    } else if (!grid->legacy) {
        ok = false;
    } else if (!strcmp(api, "mongoc_gridfs_destroy") && !grid->file && !grid->list) {
        destroy_grid(grid);
        ok = true;
    } else if (!strcmp(api, "mongoc_gridfs_find_one_with_opts") && !grid->file) {
        bson_t filter, opts;
        subdoc(req, "filter", &filter);
        subdoc(req, "opts", &opts);
        grid->file = mongoc_gridfs_find_one_with_opts(grid->legacy, &filter, &opts, &err);
        ok = grid->file != NULL;
        bson_destroy(&opts);
        bson_destroy(&filter);
    } else if (!grid->file) {
        ok = invoke_file_api(grid, req, output, &err);
    } else if (!strcmp(api, "mongoc_gridfs_file_get_id")) {
        ok = BSON_APPEND_VALUE(output, "id", mongoc_gridfs_file_get_id(grid->file));
    } else if (!strcmp(api, "mongoc_gridfs_file_readv")) {
        uint8_t buf[256];
        mongoc_iovec_t iov = {0};
        iov.iov_base = buf;
        iov.iov_len = sizeof buf;
        bson_iter_t it;
        size_t minimum = 1;
        if (bson_iter_init_find(&it, req, "minimum")) {
            if (!BSON_ITER_HOLDS_INT32(&it)) exit(2);
            minimum = (size_t)bson_iter_int32(&it);
            if (!minimum || minimum > sizeof buf) exit(2);
        }
        ssize_t count = mongoc_gridfs_file_readv(grid->file, &iov, 1, minimum, 0);
        BSON_APPEND_INT64(output, "count", count);
        ok = count >= 0 && (size_t)count <= sizeof buf;
        if (ok) {
            BSON_APPEND_BINARY(output, "data", BSON_SUBTYPE_BINARY, buf, (uint32_t)count);
        }
    } else if (!strcmp(api, "mongoc_gridfs_file_error")) {
        BSON_APPEND_BOOL(output, "hasError", mongoc_gridfs_file_error(grid->file, &err));
        ok = true;
    } else if (!strcmp(api, "mongoc_gridfs_file_destroy")) {
        if (grid->stream) exit(2);
        mongoc_gridfs_file_destroy(grid->file);
        grid->file = NULL;
        ok = true;
    } else {
        ok = invoke_file_api(grid, req, output, &err);
    }
    BSON_APPEND_BOOL(output, "success", ok);
    if (err.code) {
        grid_error(output, &err);
    }
}

bool invoke_grid(mongoc_client_t *client, grid_state_t *grid, const bson_t *req, bson_t *output) {
    const char *api = text(req, "api");
    if (!strcmp(api, "mongoc_client_get_gridfs") ||
        (!strncmp(api, "mongoc_gridfs_", sizeof("mongoc_gridfs_") - 1) &&
         strncmp(api, "mongoc_gridfs_bucket_", sizeof("mongoc_gridfs_bucket_") - 1))) {
        invoke_grid_file(client, grid, req, output);
        return true;
    }
    if (strncmp(api, "mongoc_gridfs_bucket_", sizeof("mongoc_gridfs_bucket_") - 1) &&
        strncmp(api, "mongoc_stream_", sizeof("mongoc_stream_") - 1)) {
        return false;
    }
    bson_error_t err = {0};
    bson_iter_t it;
    bson_t opts;
    bool ok = false;
    if (!strcmp(api, "mongoc_gridfs_bucket_new") && !grid->bucket) {
        mongoc_database_t *db = mongoc_client_get_database(client, "contract");
        subdoc(req, "opts", &opts);
        grid->bucket = mongoc_gridfs_bucket_new(db, &opts, NULL, &err);
        if (bson_has_field(req, "checkBucketName")) {
            BSON_APPEND_BOOL(output, "invalidNamespace", err.domain == MONGOC_ERROR_NAMESPACE &&
                             err.code == MONGOC_ERROR_NAMESPACE_INVALID);
            BSON_APPEND_BOOL(output, "invalidArgument", err.domain == MONGOC_ERROR_COMMAND &&
                             err.code == MONGOC_ERROR_COMMAND_INVALID_ARG);
        }
        bson_destroy(&opts);
        mongoc_database_destroy(db);
        ok = grid->bucket != NULL;
    } else if (grid->legacy && !strcmp(api, "mongoc_stream_file_new")) {
        ok = invoke_copy(grid, req, output, &err);
    } else if (grid->legacy && grid->file) {
        ok = invoke_file_stream(grid, req, output);
    } else if (!grid->bucket) {
        ok = false;
    } else if (bson_has_field(req, "sourcePrefix") || bson_has_field(req, "destinationLimit") ||
               bson_has_field(req, "firstWrite") || bson_has_field(req, "writeOffset") ||
               bson_has_field(req, "writeCount")) {
        if (grid->stream || grid->caller.handle) exit(2);
        ok = invoke_partial(grid, req, output, &err);
    } else if (!strcmp(api, "mongoc_stream_file_new") || grid->caller.handle) {
        if (grid->stream) exit(2);
        ok = invoke_copy(grid, req, output, &err);
    } else if (!strcmp(api, "mongoc_gridfs_bucket_destroy") && !grid->stream) {
        destroy_grid(grid);
        ok = true;
    } else if (!strcmp(api, "mongoc_gridfs_bucket_open_upload_stream") && !grid->stream) {
        bson_value_t generated = {0};
        subdoc(req, "opts", &opts);
        grid->stream = mongoc_gridfs_bucket_open_upload_stream(
            grid->bucket, text(req, "filename"), &opts, &generated, &err);
        grid->upload = true;
        ok = grid->stream != NULL;
        if (ok) {
            BSON_APPEND_VALUE(output, "id", &generated);
            if (bson_has_field(req, "keepUploadId")) {
                if (grid->generated_id.value_type != BSON_TYPE_EOD || generated.value_type != BSON_TYPE_OID) exit(2);
                bson_value_copy(&generated, &grid->generated_id);
            }
            bson_value_destroy(&generated);
        }
        bson_destroy(&opts);
    } else if (!strcmp(api, "mongoc_gridfs_bucket_open_upload_stream_with_id") && !grid->stream) {
        subdoc(req, "opts", &opts);
        grid->stream = mongoc_gridfs_bucket_open_upload_stream_with_id(
            grid->bucket, file_id(req, &it), text(req, "filename"), &opts, &err);
        if (bson_has_field(req, "observeUploadClock")) observe_date(output, "openedAt");
        grid->upload = true;
        ok = grid->stream != NULL;
        bson_destroy(&opts);
    } else if (!strcmp(api, "mongoc_gridfs_bucket_open_download_stream") && !grid->stream) {
        const bson_value_t *id;
        if (bson_has_field(req, "useUploadId")) {
            if (grid->generated_id.value_type != BSON_TYPE_OID || bson_has_field(req, "id")) exit(2);
            id = &grid->generated_id;
        } else {
            id = file_id(req, &it);
        }
        grid->stream = mongoc_gridfs_bucket_open_download_stream(grid->bucket, id, &err);
        grid->upload = false;
        ok = grid->stream != NULL;
    } else if (!strcmp(api, "mongoc_gridfs_bucket_find")) {
        bson_t filter;
        subdoc(req, "filter", &filter);
        subdoc(req, "opts", &opts);
        ok = drain(mongoc_gridfs_bucket_find(grid->bucket, &filter, &opts), output, &err);
        bson_destroy(&opts);
        bson_destroy(&filter);
    } else if (!strcmp(api, "mongoc_gridfs_bucket_delete_by_id")) {
        ok = mongoc_gridfs_bucket_delete_by_id(grid->bucket, file_id(req, &it), &err);
    } else if (!grid->stream) {
        ok = false;
    } else if (!strcmp(api, "mongoc_stream_write") && grid->upload) {
        const uint8_t *bytes;
        uint32_t len;
        bson_subtype_t subtype;
        if (!bson_iter_init_find(&it, req, "data") || !BSON_ITER_HOLDS_BINARY(&it)) {
            exit(2);
        }
        bson_iter_binary(&it, &subtype, &len, &bytes);
        if (subtype != BSON_SUBTYPE_BINARY || !len) {
            exit(2);
        }
        ssize_t n = mongoc_stream_write(grid->stream, (void *) bytes, len, 0);
        BSON_APPEND_INT64(output, "count", n);
        ok = n >= 0;
    } else if (!strcmp(api, "mongoc_stream_read") && !grid->upload) {
        uint8_t data[65536];
        if (!bson_iter_init_find(&it, req, "size") || !BSON_ITER_HOLDS_INT32(&it)) {
            exit(2);
        }
        int32_t size = bson_iter_int32(&it);
        if (size <= 0 || (size_t)size > sizeof data) {
            exit(2);
        }
        ssize_t n = mongoc_stream_read(grid->stream, data, (size_t)size, 1, 0);
        BSON_APPEND_INT64(output, "count", n);
        ok = n >= 0 && n <= size;
        if (ok) {
            BSON_APPEND_BINARY(output, "data", BSON_SUBTYPE_BINARY, data, (uint32_t)n);
        }
    } else if (!strcmp(api, "mongoc_gridfs_bucket_abort_upload") && grid->upload) {
        ok = mongoc_gridfs_bucket_abort_upload(grid->stream);
    } else if (!strcmp(api, "mongoc_stream_close")) {
        bool clock = bson_has_field(req, "observeUploadClock");
        if (clock) {
            if (!grid->stream || !grid->upload) exit(2);
            /* Separate the opening date from even a zero-byte completion. */
            mongoc_usleep_default_impl(10000, NULL);
            observe_date(output, "closeStartedAt");
        }
        int status = mongoc_stream_close(grid->stream);
        if (clock) observe_date(output, "closeFinishedAt");
        BSON_APPEND_INT32(output, "status", status);
        ok = status == 0;
    } else if (!strcmp(api, "mongoc_gridfs_bucket_stream_error")) {
        bool has_error = mongoc_gridfs_bucket_stream_error(grid->stream, &err);
        BSON_APPEND_BOOL(output, "hasError", has_error);
        ok = true;
    } else if (!strcmp(api, "mongoc_stream_destroy")) {
        mongoc_stream_destroy(grid->stream);
        grid->stream = NULL;
        ok = true;
    }
    BSON_APPEND_BOOL(output, "success", ok);
    if (err.code) {
        grid_error(output, &err);
    }
    return true;
}
