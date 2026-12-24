/* Public GridFS file and file-list calls. All persistent effects and cursor
 * decisions belong to the pinned driver. No path or descriptor comes from a plan. */
#include "driver.h"

#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <stdlib.h>
#include <string.h>

static bool create_file(grid_state_t *grid, const bson_t *req, bson_t *out, bool stream) {
    mongoc_gridfs_file_opt_t opt = {0};
    opt.filename = text(req, "filename");
    bson_iter_t it;
    if (bson_iter_init_find(&it, req, "chunkSize")) {
        if (!BSON_ITER_HOLDS_INT32(&it)) exit(2);
        opt.chunk_size = bson_iter_int32(&it);
        if (opt.chunk_size <= 0 || opt.chunk_size > 65536) exit(2);
    }
    if (!stream) {
        grid->file = mongoc_gridfs_create_file(grid->legacy, &opt);
    } else {
        caller_stream_t *source = &grid->caller;
        if (!source->source || !source->file || !source->handle) exit(2);
        grid->file = mongoc_gridfs_create_file_from_stream(grid->legacy, source->handle, &opt);
        /* On reaching EOF libmongoc consumes the file stream. Inspect only
         * our duplicate descriptor number, never a possibly freed handle. */
        bool released = fcntl(source->descriptor, F_GETFD) < 0 && errno == EBADF;
        BSON_APPEND_BOOL(out, "released", released);
        if (released || grid->file) source->handle = NULL;
        destroy_caller(source);
    }
    return grid->file != NULL;
}

static bool write_file(mongoc_gridfs_file_t *file, mongoc_stream_t *stream, const bson_t *req, bson_t *out) {
    bson_iter_t it, entries;
    if (!bson_iter_init_find(&it, req, "buffers") || !BSON_ITER_HOLDS_ARRAY(&it) ||
        !bson_iter_recurse(&it, &entries)) exit(2);
    mongoc_iovec_t iov[2] = {0};
    uint8_t bytes[2][256];
    size_t n = 0;
    while (bson_iter_next(&entries)) {
        const uint8_t *data;
        uint32_t size;
        bson_subtype_t subtype;
        if (n >= 2 || !BSON_ITER_HOLDS_BINARY(&entries)) exit(2);
        bson_iter_binary(&entries, &subtype, &size, &data);
        if (!size || size > sizeof bytes[n] || subtype != BSON_SUBTYPE_BINARY) exit(2);
        iov[n].iov_base = memcpy(bytes[n], data, size);
        iov[n++].iov_len = size;
    }
    if (!n) exit(2);
    ssize_t count = stream ? mongoc_stream_writev(stream, iov, n, 0) : mongoc_gridfs_file_writev(file, iov, n, 0);
    BSON_APPEND_INT64(out, "count", count);
    return count >= 0;
}

static bool scatter(mongoc_stream_t *stream, const bson_t *req, bson_t *out) {
    bson_iter_t it, entries;
    if (!bson_iter_init_find(&it, req, "sizes") || !BSON_ITER_HOLDS_ARRAY(&it) ||
        !bson_iter_recurse(&it, &entries)) exit(2);
    mongoc_iovec_t iov[2] = {0};
    uint8_t bytes[2][256] = {0};
    size_t lengths[2], total = 0;
    for (size_t i = 0; i < 2; i++) {
        if (!bson_iter_next(&entries) || !BSON_ITER_HOLDS_INT32(&entries)) exit(2);
        int32_t size = bson_iter_int32(&entries);
        if (size <= 0 || (size_t)size > sizeof bytes[i]) exit(2);
        iov[i].iov_base = bytes[i];
        iov[i].iov_len = lengths[i] = (size_t)size;
        total += lengths[i];
    }
    if (bson_iter_next(&entries)) exit(2);
    ssize_t count = mongoc_stream_readv(stream, iov, 2, total, 0);
    BSON_APPEND_INT64(out, "count", count);
    if (count < 0 || (size_t)count > total) return false;
    bson_array_builder_t *buffers;
    if (!BSON_APPEND_ARRAY_BUILDER_BEGIN(out, "buffers", &buffers)) exit(2);
    size_t left = (size_t)count;
    for (size_t i = 0; i < 2; i++) {
        size_t n = left < lengths[i] ? left : lengths[i];
        if (!bson_array_builder_append_binary(buffers, BSON_SUBTYPE_BINARY, bytes[i], (uint32_t)n)) exit(2);
        left -= n;
    }
    return bson_append_array_builder_end(out, buffers);
}

bool invoke_file_stream(grid_state_t *grid, const bson_t *req, bson_t *out) {
    const char *api = text(req, "api");
    mongoc_stream_t *stream = grid->stream;
    if (!stream) {
        if (strcmp(api, "mongoc_stream_gridfs_new")) exit(2);
        grid->file_base = grid->stream = mongoc_stream_gridfs_new(grid->file);
        return grid->stream != NULL;
    }
    if (!strcmp(api, "mongoc_stream_buffered_new")) {
        bson_iter_t it;
        if (stream != grid->file_base || !bson_iter_init_find(&it, req, "capacity") ||
            !BSON_ITER_HOLDS_INT32(&it) || bson_iter_int32(&it) != 2) exit(2);
        mongoc_stream_t *buffered = mongoc_stream_buffered_new(stream, (size_t)bson_iter_int32(&it));
        if (buffered) grid->stream = buffered;
        return buffered != NULL;
    }
    if (!strcmp(api, "mongoc_stream_get_base_stream")) {
        mongoc_stream_t *base = mongoc_stream_get_base_stream(stream);
        return BSON_APPEND_BOOL(out, "self", base == stream) && BSON_APPEND_BOOL(out, "grid", base == grid->file_base);
    }
    if (!strcmp(api, "mongoc_stream_check_closed"))
        return BSON_APPEND_BOOL(out, "value", mongoc_stream_check_closed(stream));
    if (!strcmp(api, "mongoc_stream_timed_out"))
        return BSON_APPEND_BOOL(out, "value", mongoc_stream_timed_out(stream));
    if (!strcmp(api, "mongoc_stream_should_retry"))
        return BSON_APPEND_BOOL(out, "value", mongoc_stream_should_retry(stream));
    if (!strcmp(api, "mongoc_stream_poll")) {
        mongoc_stream_poll_t p = {.stream = stream, .events = POLLIN};
        errno = 0;
        ssize_t count = mongoc_stream_poll(&p, 1, 0);
        bool invalid = errno == EINVAL;
        BSON_APPEND_INT64(out, "count", count);
        BSON_APPEND_BOOL(out, "invalid", invalid);
        return count >= 0;
    }
    if (!strcmp(api, "mongoc_stream_writev")) return write_file(NULL, stream, req, out);
    if (!strcmp(api, "mongoc_stream_readv")) return scatter(stream, req, out);
    if (!strcmp(api, "mongoc_stream_close") || !strcmp(api, "mongoc_stream_flush")) {
        errno = 0;
        int status = !strcmp(api, "mongoc_stream_close") ? mongoc_stream_close(stream) : mongoc_stream_flush(stream);
        int error_number = errno;
        BSON_APPEND_BOOL(out, "errnoSet", error_number != 0);
        BSON_APPEND_INT32(out, "status", status);
        return status == 0;
    }
    if (!strcmp(api, "mongoc_stream_failed")) mongoc_stream_failed(stream);
    else if (!strcmp(api, "mongoc_stream_destroy")) mongoc_stream_destroy(stream);
    else exit(2);
    grid->stream = grid->file_base = NULL;
    return true;
}

static bool seek_file(mongoc_gridfs_file_t *file, const bson_t *req, bson_t *out) {
    bson_iter_t delta;
    if (!bson_iter_init_find(&delta, req, "delta") || !BSON_ITER_HOLDS_INT64(&delta)) exit(2);
    const char *origin = text(req, "origin");
    int whence;
    if (!strcmp(origin, "set")) whence = SEEK_SET;
    else if (!strcmp(origin, "end")) whence = SEEK_END;
    else if (!strcmp(origin, "current")) whence = SEEK_CUR;
    else exit(2);
    errno = 0;
    int status = mongoc_gridfs_file_seek(file, bson_iter_int64(&delta), whence);
    bool invalid = errno == EINVAL;
    BSON_APPEND_INT32(out, "status", status);
    BSON_APPEND_BOOL(out, "invalid", invalid);
    return status == 0;
}

static bool file_fields(mongoc_gridfs_file_t *file, const bson_t *req, bson_t *out, bson_error_t *err) {
    const char *api = text(req, "api");
    if (!strcmp(api, "mongoc_gridfs_file_set_id")) {
        bson_iter_t it;
        if (!bson_iter_init_find(&it, req, "id")) exit(2);
        return mongoc_gridfs_file_set_id(file, bson_iter_value(&it), err);
    }
    if (!strcmp(api, "mongoc_gridfs_file_writev")) return write_file(file, NULL, req, out);
    if (!strcmp(api, "mongoc_gridfs_file_seek")) return seek_file(file, req, out);
    if (!strcmp(api, "mongoc_gridfs_file_save")) return mongoc_gridfs_file_save(file);
    if (!strcmp(api, "mongoc_gridfs_file_remove")) return mongoc_gridfs_file_remove(file, err);
    if (!strcmp(api, "mongoc_gridfs_file_tell")) {
        uint64_t pos = mongoc_gridfs_file_tell(file);
        return pos <= INT64_MAX && BSON_APPEND_INT64(out, "position", (int64_t)pos);
    }
    if (!strcmp(api, "mongoc_gridfs_file_get_length"))
        return BSON_APPEND_INT64(out, "value", mongoc_gridfs_file_get_length(file));
    if (!strcmp(api, "mongoc_gridfs_file_get_chunk_size"))
        return BSON_APPEND_INT32(out, "value", mongoc_gridfs_file_get_chunk_size(file));
    if (!strcmp(api, "mongoc_gridfs_file_get_upload_date"))
        return BSON_APPEND_DATE_TIME(out, "value", mongoc_gridfs_file_get_upload_date(file));
    if (!strcmp(api, "mongoc_gridfs_file_get_aliases")) {
        const bson_t *aliases = mongoc_gridfs_file_get_aliases(file);
        return aliases && BSON_APPEND_ARRAY(out, "value", aliases);
    }
    if (!strcmp(api, "mongoc_gridfs_file_get_metadata")) {
        const bson_t *metadata = mongoc_gridfs_file_get_metadata(file);
        return metadata && BSON_APPEND_DOCUMENT(out, "value", metadata);
    }
    const char *value;
    if (!strcmp(api, "mongoc_gridfs_file_get_filename")) value = mongoc_gridfs_file_get_filename(file);
    else if (!strcmp(api, "mongoc_gridfs_file_get_md5")) value = mongoc_gridfs_file_get_md5(file);
    else if (!strcmp(api, "mongoc_gridfs_file_get_content_type")) value = mongoc_gridfs_file_get_content_type(file);
    else {
        if (!strcmp(api, "mongoc_gridfs_file_set_filename")) mongoc_gridfs_file_set_filename(file, text(req, "value"));
        else if (!strcmp(api, "mongoc_gridfs_file_set_md5")) mongoc_gridfs_file_set_md5(file, text(req, "value"));
        else if (!strcmp(api, "mongoc_gridfs_file_set_content_type"))
            mongoc_gridfs_file_set_content_type(file, text(req, "value"));
        else {
            bson_t data;
            subdoc(req, "value", &data);
            if (!strcmp(api, "mongoc_gridfs_file_set_aliases")) mongoc_gridfs_file_set_aliases(file, &data);
            else if (!strcmp(api, "mongoc_gridfs_file_set_metadata")) mongoc_gridfs_file_set_metadata(file, &data);
            else exit(2);
            bson_destroy(&data);
        }
        return true;
    }
    return value && BSON_APPEND_UTF8(out, "value", value);
}

bool invoke_file_api(grid_state_t *grid, const bson_t *req, bson_t *out, bson_error_t *err) {
    const char *api = text(req, "api");
    if (grid->file) return file_fields(grid->file, req, out, err);
    if (grid->list) {
        if (!strcmp(api, "mongoc_gridfs_file_list_next")) {
            grid->file = mongoc_gridfs_file_list_next(grid->list);
            return BSON_APPEND_BOOL(out, "found", grid->file != NULL);
        }
        if (!strcmp(api, "mongoc_gridfs_file_list_error")) {
            bool failed = mongoc_gridfs_file_list_error(grid->list, err);
            return BSON_APPEND_BOOL(out, "hasError", failed);
        }
        if (strcmp(api, "mongoc_gridfs_file_list_destroy")) exit(2);
        mongoc_gridfs_file_list_destroy(grid->list);
        grid->list = NULL;
        return true;
    }
    if (!strcmp(api, "mongoc_gridfs_get_files") || !strcmp(api, "mongoc_gridfs_get_chunks")) {
        mongoc_collection_t *borrowed = !strcmp(api, "mongoc_gridfs_get_files") ?
            mongoc_gridfs_get_files(grid->legacy) : mongoc_gridfs_get_chunks(grid->legacy);
        return borrowed && BSON_APPEND_UTF8(out, "name", mongoc_collection_get_name(borrowed));
    }
    if (!strcmp(api, "mongoc_gridfs_create_file")) return create_file(grid, req, out, false);
    if (!strcmp(api, "mongoc_gridfs_create_file_from_stream")) return create_file(grid, req, out, true);
    if (!strcmp(api, "mongoc_gridfs_find_one_by_filename")) {
        grid->file = mongoc_gridfs_find_one_by_filename(grid->legacy, text(req, "filename"), err);
        return grid->file != NULL;
    }
    if (!strcmp(api, "mongoc_gridfs_find_with_opts")) {
        bson_t filter, opts;
        subdoc(req, "filter", &filter);
        subdoc(req, "opts", &opts);
        grid->list = mongoc_gridfs_find_with_opts(grid->legacy, &filter, &opts);
        bson_destroy(&opts);
        bson_destroy(&filter);
        return grid->list != NULL;
    }
    if (!strcmp(api, "mongoc_gridfs_remove_by_filename"))
        return mongoc_gridfs_remove_by_filename(grid->legacy, text(req, "filename"), err);
    if (!strcmp(api, "mongoc_gridfs_drop")) return mongoc_gridfs_drop(grid->legacy, err);
    return false;
}
