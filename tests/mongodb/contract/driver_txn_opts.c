/* Observe transaction and session option handles through public APIs only. */
#include "driver.h"
#include <stdlib.h>
#include <string.h>

settings_slot_t *requested_slot(settings_slot_t slots[2], const bson_t *req, const char *key) {
    bson_iter_t it;
    if (!bson_iter_init_find(&it, req, key) || !BSON_ITER_HOLDS_INT32(&it) ||
        bson_iter_int32(&it) < 0 || bson_iter_int32(&it) > 1) {
        exit(2);
    }
    return &slots[bson_iter_int32(&it)];
}

static void getter(mongoc_transaction_opt_t *txn, const char *field, bson_t *out, const char *key) {
    if (!strcmp(field, "read_concern")) {
        const mongoc_read_concern_t *rc = mongoc_transaction_opts_get_read_concern(txn);
        const char *level = rc ? mongoc_read_concern_get_level(rc) : NULL;
        if (level) {
            BSON_APPEND_UTF8(out, key, level);
            return;
        }
    } else if (!strcmp(field, "write_concern")) {
        const mongoc_write_concern_t *wc = mongoc_transaction_opts_get_write_concern(txn);
        if (wc) {
            BSON_APPEND_INT32(out, key, mongoc_write_concern_get_w(wc));
            return;
        }
    } else if (!strcmp(field, "read_prefs")) {
        const mongoc_read_prefs_t *prefs = mongoc_transaction_opts_get_read_prefs(txn);
        if (prefs) {
            BSON_APPEND_UTF8(out, key, read_mode_name(mongoc_read_prefs_get_mode(prefs)));
            return;
        }
    } else if (!strcmp(field, "max_commit_time_ms")) {
        BSON_APPEND_INT64(out, key, mongoc_transaction_opts_get_max_commit_time_ms(txn));
        return;
    } else {
        exit(2);
    }
    BSON_APPEND_NULL(out, key);
}

/* Own this copy. Exercise the next read after a change and destruction. */
void transaction_value(mongoc_transaction_opt_t *txn, bson_t *out) {
    if (!txn) {
        BSON_APPEND_NULL(out, "value");
        return;
    }
    bson_t result = BSON_INITIALIZER;
    const char *fields[] = {"read_concern", "write_concern", "read_prefs", "max_commit_time_ms"};
    for (size_t i = 0; i < sizeof fields / sizeof *fields; i++) {
        getter(txn, fields[i], &result, fields[i]);
    }
    BSON_APPEND_DOCUMENT(out, "value", &result);
    bson_destroy(&result);
    mongoc_transaction_opts_set_max_commit_time_ms(txn, 99);
    mongoc_transaction_opts_destroy(txn);
}

static bool transaction(const char *action, settings_slot_t *slot, settings_slot_t *copy,
                        const bson_t *req, bson_t *out) {
    mongoc_transaction_opt_t *txn = slot->txn;
    bson_iter_t it;
    bool has_input = bson_iter_init_find(&it, req, "input");
    if (!strcmp(action, "new") && !txn) {
        slot->txn = mongoc_transaction_opts_new();
        return slot->txn != NULL;
    } else if (!txn) {
        exit(2);
    } else if (!strcmp(action, "clone") && !copy->txn) {
        copy->txn = mongoc_transaction_opts_clone(txn);
        return copy->txn != NULL;
    } else if (!strcmp(action, "destroy")) {
        mongoc_transaction_opts_destroy(txn);
        slot->txn = NULL;
    } else if (!strncmp(action, "get_", 4)) {
        getter(txn, action + 4, out, "value");
    } else if (!strcmp(action, "set_read_concern")) {
        mongoc_read_concern_t *rc = mongoc_read_concern_new();
        if (!mongoc_read_concern_set_level(rc, text(req, "input"))) {
            exit(2);
        }
        mongoc_transaction_opts_set_read_concern(txn, rc);
        mongoc_read_concern_destroy(rc);
    } else if (!strcmp(action, "set_write_concern") && has_input && BSON_ITER_HOLDS_INT32(&it)) {
        mongoc_write_concern_t *wc = mongoc_write_concern_new();
        mongoc_write_concern_set_w(wc, bson_iter_int32(&it));
        mongoc_transaction_opts_set_write_concern(txn, wc);
        mongoc_write_concern_destroy(wc);
    } else if (!strcmp(action, "set_read_prefs")) {
        mongoc_read_prefs_t *prefs = mongoc_read_prefs_new(read_mode(req));
        mongoc_transaction_opts_set_read_prefs(txn, prefs);
        mongoc_read_prefs_destroy(prefs);
    } else if (!strcmp(action, "set_max_commit_time_ms") && has_input && BSON_ITER_HOLDS_INT64(&it)) {
        mongoc_transaction_opts_set_max_commit_time_ms(txn, bson_iter_int64(&it));
    } else {
        exit(2);
    }
    return true;
}

bool observe_session_options(const char *api, settings_slot_t slots[2], settings_slot_t *slot,
                             const bson_t *req, bson_t *out) {
    settings_slot_t *copy = &slots[1];
    if (!strncmp(api, "mongoc_transaction_opts_", strlen("mongoc_transaction_opts_"))) {
        return transaction(api + strlen("mongoc_transaction_opts_"), slot, copy, req, out);
    }
    const char *action = api + strlen("mongoc_session_opts_");
    mongoc_session_opt_t *opts = slot->session_opts;
    bson_iter_t it;
    bool has_input = bson_iter_init_find(&it, req, "input");
    if (!strcmp(action, "new") && !opts) {
        slot->session_opts = mongoc_session_opts_new();
        return slot->session_opts != NULL;
    } else if (!opts) {
        exit(2);
    } else if (!strcmp(action, "clone") && !copy->session_opts) {
        copy->session_opts = mongoc_session_opts_clone(opts);
        return copy->session_opts != NULL;
    } else if (!strcmp(action, "destroy")) {
        mongoc_session_opts_destroy(opts);
        slot->session_opts = NULL;
    } else if (!strcmp(action, "set_default_transaction_opts")) {
        mongoc_transaction_opt_t *txn = requested_slot(slots, req, "transactionSlot")->txn;
        if (!txn) {
            exit(2);
        }
        mongoc_session_opts_set_default_transaction_opts(opts, txn);
    } else if (!strcmp(action, "get_default_transaction_opts")) {
        const mongoc_transaction_opt_t *borrowed = mongoc_session_opts_get_default_transaction_opts(opts);
        transaction_value(borrowed ? mongoc_transaction_opts_clone(borrowed) : NULL, out);
    } else if (!strcmp(action, "set_snapshot_time") && has_input && BSON_ITER_HOLDS_TIMESTAMP(&it)) {
        uint32_t timestamp, increment;
        bson_iter_timestamp(&it, &timestamp, &increment);
        mongoc_session_opts_set_snapshot_time(opts, timestamp, increment);
    } else if (!strcmp(action, "get_snapshot_time")) {
        uint32_t timestamp, increment;
        if (!mongoc_session_opts_get_snapshot_time(opts, &timestamp, &increment)) {
            BSON_APPEND_NULL(out, "value");
            return false;
        }
        BSON_APPEND_TIMESTAMP(out, "value", timestamp, increment);
    } else if (!strcmp(action, "set_snapshot") && has_input && BSON_ITER_HOLDS_BOOL(&it)) {
        mongoc_session_opts_set_snapshot(opts, bson_iter_bool(&it));
    } else if (!strcmp(action, "get_snapshot")) {
        BSON_APPEND_BOOL(out, "value", mongoc_session_opts_get_snapshot(opts));
    } else if (!strcmp(action, "set_causal_consistency") && has_input && BSON_ITER_HOLDS_BOOL(&it)) {
        mongoc_session_opts_set_causal_consistency(opts, bson_iter_bool(&it));
    } else if (!strcmp(action, "get_causal_consistency")) {
        BSON_APPEND_BOOL(out, "value", mongoc_session_opts_get_causal_consistency(opts));
    } else {
        exit(2);
    }
    return true;
}
