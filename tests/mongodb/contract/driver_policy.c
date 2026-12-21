/* Accessors return data borrowed from the active handle. Copy into BSON now. */
#include "driver.h"
#include <stdlib.h>
#include <string.h>

static void string_result(bson_t *out, const char *value) {
    if (value) {
        BSON_APPEND_UTF8(out, "value", value);
    } else {
        BSON_APPEND_NULL(out, "value");
    }
}

static int64_t integer(const bson_t *req, bson_type_t type) {
    bson_iter_t it;
    if (!bson_iter_init_find(&it, req, "value") || bson_iter_type(&it) != type) {
        exit(2);
    }
    return bson_iter_as_int64(&it);
}

static bool append_options(const bson_t *req, bson_t *out, mongoc_read_concern_t *read,
                           mongoc_write_concern_t *write) {
    bson_t input, options;
    subdoc(req, "options", &input);
    bson_copy_to(&input, &options);
    bool ok = read ? mongoc_read_concern_append(read, &options) : mongoc_write_concern_append(write, &options);
    BSON_APPEND_DOCUMENT(out, "options", &options);
    bson_destroy(&options);
    bson_destroy(&input);
    return ok;
}

static bool read_level(const char *api, settings_slot_t *slot, settings_slot_t *copy,
                       const bson_t *req, bson_t *out) {
    mongoc_read_concern_t *read = slot->read;
    if (!strcmp(api, "mongoc_read_concern_new") && !read) {
        slot->read = mongoc_read_concern_new();
        return slot->read != NULL;
    } else if (!read) {
        exit(2);
    } else if (!strcmp(api, "mongoc_read_concern_copy") && !copy->read) {
        copy->read = mongoc_read_concern_copy(read);
        return copy->read != NULL;
    } else if (!strcmp(api, "mongoc_read_concern_destroy")) {
        mongoc_read_concern_destroy(read);
        slot->read = NULL;
    } else if (!strcmp(api, "mongoc_read_concern_get_level")) {
        string_result(out, mongoc_read_concern_get_level(read));
    } else if (!strcmp(api, "mongoc_read_concern_is_default")) {
        BSON_APPEND_BOOL(out, "value", mongoc_read_concern_is_default(read));
    } else if (!strcmp(api, "mongoc_read_concern_set_level")) {
        return mongoc_read_concern_set_level(read, text(req, "value"));
    } else if (!strcmp(api, "mongoc_read_concern_append")) {
        return append_options(req, out, read, NULL);
    } else {
        exit(2);
    }
    return true;
}

static const struct {
    const char *name;
    mongoc_read_mode_t mode;
} modes[] = {
    {"primary", MONGOC_READ_PRIMARY},
    {"secondary", MONGOC_READ_SECONDARY},
    {"primaryPreferred", MONGOC_READ_PRIMARY_PREFERRED},
    {"secondaryPreferred", MONGOC_READ_SECONDARY_PREFERRED},
    {"nearest", MONGOC_READ_NEAREST}
};

static mongoc_read_mode_t read_mode(const bson_t *req) {
    const char *name = text(req, "mode");
    for (size_t i = 0; i < sizeof modes / sizeof *modes; ++i) {
        if (!strcmp(name, modes[i].name)) {
            return modes[i].mode;
        }
    }
    exit(2);
}

const char *read_mode_name(mongoc_read_mode_t mode) {
    for (size_t i = 0; i < sizeof modes / sizeof *modes; ++i) {
        if (mode == modes[i].mode) {
            return modes[i].name;
        }
    }
    return NULL;
}

/* These two specific public methods are deprecated in the pinned release. */
#pragma GCC diagnostic push
#pragma GCC diagnostic ignored "-Wdeprecated-declarations"
static void observe_hedge(mongoc_read_prefs_t *prefs, bson_t *out) {
    BSON_APPEND_DOCUMENT(out, "value", mongoc_read_prefs_get_hedge(prefs));
}

static void set_hedge(mongoc_read_prefs_t *prefs, const bson_t *value) {
    mongoc_read_prefs_set_hedge(prefs, value);
}
#pragma GCC diagnostic pop

static bool preferences(const char *api, settings_slot_t *slot, settings_slot_t *copy,
                        const bson_t *req, bson_t *out) {
    mongoc_read_prefs_t *prefs = slot->prefs;
    if (!strcmp(api, "mongoc_read_prefs_new") && !prefs) {
        slot->prefs = mongoc_read_prefs_new(read_mode(req));
        return slot->prefs != NULL;
    } else if (!prefs) {
        exit(2);
    } else if (!strcmp(api, "mongoc_read_prefs_copy") && !copy->prefs) {
        copy->prefs = mongoc_read_prefs_copy(prefs);
        return copy->prefs != NULL;
    } else if (!strcmp(api, "mongoc_read_prefs_destroy")) {
        mongoc_read_prefs_destroy(prefs);
        slot->prefs = NULL;
    } else if (!strcmp(api, "mongoc_read_prefs_get_mode")) {
        string_result(out, read_mode_name(mongoc_read_prefs_get_mode(prefs)));
    } else if (!strcmp(api, "mongoc_read_prefs_set_mode")) {
        mongoc_read_prefs_set_mode(prefs, read_mode(req));
    } else if (!strcmp(api, "mongoc_read_prefs_get_tags")) {
        BSON_APPEND_ARRAY(out, "value", mongoc_read_prefs_get_tags(prefs));
    } else if (!strcmp(api, "mongoc_read_prefs_get_max_staleness_seconds")) {
        BSON_APPEND_INT64(out, "value", mongoc_read_prefs_get_max_staleness_seconds(prefs));
    } else if (!strcmp(api, "mongoc_read_prefs_set_max_staleness_seconds")) {
        mongoc_read_prefs_set_max_staleness_seconds(prefs, integer(req, BSON_TYPE_INT64));
    } else if (!strcmp(api, "mongoc_read_prefs_is_valid")) {
        BSON_APPEND_BOOL(out, "value", mongoc_read_prefs_is_valid(prefs));
    } else if (!strcmp(api, "mongoc_read_prefs_get_hedge")) {
        observe_hedge(prefs, out);
    } else {
        bson_t view;
        subdoc(req, "value", &view);
        const bson_t *value = bson_has_field(req, "value") ? &view : NULL;
        if (!strcmp(api, "mongoc_read_prefs_set_tags")) {
            mongoc_read_prefs_set_tags(prefs, value);
        } else if (!strcmp(api, "mongoc_read_prefs_add_tag")) {
            mongoc_read_prefs_add_tag(prefs, value);
        } else if (!strcmp(api, "mongoc_read_prefs_set_hedge")) {
            set_hedge(prefs, value);
        } else {
            exit(2);
        }
        bson_destroy(&view);
    }
    return true;
}

static bool write_level(const char *api, settings_slot_t *slot, settings_slot_t *copy,
                        const bson_t *req, bson_t *out) {
    mongoc_write_concern_t *wc = slot->write;
    if (!strcmp(api, "mongoc_write_concern_new") && !wc) {
        slot->write = mongoc_write_concern_new();
        return slot->write != NULL;
    } else if (!wc) {
        exit(2);
    } else if (!strcmp(api, "mongoc_write_concern_copy") && !copy->write) {
        copy->write = mongoc_write_concern_copy(wc);
        return copy->write != NULL;
    } else if (!strcmp(api, "mongoc_write_concern_destroy")) {
        mongoc_write_concern_destroy(wc);
        slot->write = NULL;
    } else if (!strcmp(api, "mongoc_write_concern_get_journal")) {
        BSON_APPEND_BOOL(out, "value", mongoc_write_concern_get_journal(wc));
    } else if (!strcmp(api, "mongoc_write_concern_journal_is_set")) {
        BSON_APPEND_BOOL(out, "value", mongoc_write_concern_journal_is_set(wc));
    } else if (!strcmp(api, "mongoc_write_concern_set_journal")) {
        bson_iter_t it;
        if (!bson_iter_init_find(&it, req, "value") || !BSON_ITER_HOLDS_BOOL(&it)) {
            exit(2);
        }
        mongoc_write_concern_set_journal(wc, bson_iter_bool(&it));
    } else if (!strcmp(api, "mongoc_write_concern_get_w")) {
        BSON_APPEND_INT32(out, "value", mongoc_write_concern_get_w(wc));
    } else if (!strcmp(api, "mongoc_write_concern_set_w")) {
        mongoc_write_concern_set_w(wc, (int32_t) integer(req, BSON_TYPE_INT32));
    } else if (!strcmp(api, "mongoc_write_concern_set_wtag")) {
        mongoc_write_concern_set_wtag(wc, text(req, "value"));
    } else if (!strcmp(api, "mongoc_write_concern_get_wtag")) {
        string_result(out, mongoc_write_concern_get_wtag(wc));
    } else if (!strcmp(api, "mongoc_write_concern_get_wmajority")) {
        BSON_APPEND_BOOL(out, "value", mongoc_write_concern_get_wmajority(wc));
    } else if (!strcmp(api, "mongoc_write_concern_set_wmajority")) {
        mongoc_write_concern_set_wmajority(wc, (int32_t) integer(req, BSON_TYPE_INT32));
    } else if (!strcmp(api, "mongoc_write_concern_get_wtimeout")) {
        BSON_APPEND_INT32(out, "value", mongoc_write_concern_get_wtimeout(wc));
    } else if (!strcmp(api, "mongoc_write_concern_get_wtimeout_int64")) {
        BSON_APPEND_INT64(out, "value", mongoc_write_concern_get_wtimeout_int64(wc));
    } else if (!strcmp(api, "mongoc_write_concern_set_wtimeout")) {
        mongoc_write_concern_set_wtimeout(wc, (int32_t) integer(req, BSON_TYPE_INT32));
    } else if (!strcmp(api, "mongoc_write_concern_set_wtimeout_int64")) {
        mongoc_write_concern_set_wtimeout_int64(wc, integer(req, BSON_TYPE_INT64));
    } else if (!strcmp(api, "mongoc_write_concern_is_acknowledged")) {
        BSON_APPEND_BOOL(out, "value", mongoc_write_concern_is_acknowledged(wc));
    } else if (!strcmp(api, "mongoc_write_concern_is_valid")) {
        BSON_APPEND_BOOL(out, "value", mongoc_write_concern_is_valid(wc));
    } else if (!strcmp(api, "mongoc_write_concern_is_default")) {
        BSON_APPEND_BOOL(out, "value", mongoc_write_concern_is_default(wc));
    } else if (!strcmp(api, "mongoc_write_concern_append")) {
        return append_options(req, out, NULL, wc);
    } else {
        exit(2);
    }
    return true;
}

bool observe_policy(const char *api, settings_slot_t *slot, settings_slot_t *copy,
                    const bson_t *req, bson_t *out) {
    if (!strncmp(api, "mongoc_read_concern_", strlen("mongoc_read_concern_"))) {
        return read_level(api, slot, copy, req, out);
    }
    if (!strncmp(api, "mongoc_read_prefs_", strlen("mongoc_read_prefs_"))) {
        return preferences(api, slot, copy, req, out);
    }
    return write_level(api, slot, copy, req, out);
}
