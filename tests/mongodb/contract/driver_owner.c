/* Calls routed through the particular live handle named by the history. */
#include "driver.h"
#include <stdlib.h>
#include <string.h>

static void report_string(bson_t *out, const char *value) {
    if (value) {
        BSON_APPEND_UTF8(out, "value", value);
    } else {
        BSON_APPEND_NULL(out, "value");
    }
}

static void report_level(bson_t *out, const mongoc_read_concern_t *rc) {
    report_string(out, rc ? mongoc_read_concern_get_level(rc) : NULL);
}

static void report_w(bson_t *out, const mongoc_write_concern_t *wc) {
    if (wc) {
        BSON_APPEND_INT32(out, "value", mongoc_write_concern_get_w(wc));
    } else {
        BSON_APPEND_NULL(out, "value");
    }
}

static void report_mode(bson_t *out, const mongoc_read_prefs_t *rp) {
    report_string(out, rp ? read_mode_name(mongoc_read_prefs_get_mode(rp)) : NULL);
}

static void policy(const char *api, const char *owner, settings_slot_t *slot,
                   mongoc_client_t *client, mongoc_uri_t *uri, bson_t *out) {
    if (!strcmp(owner, "uri")) {
        if (!uri) {
            exit(2);
        }
        if (!strcmp(api, "mongoc_uri_get_read_concern")) {
            report_level(out, mongoc_uri_get_read_concern(uri));
        } else if (!strcmp(api, "mongoc_uri_get_write_concern")) {
            report_w(out, mongoc_uri_get_write_concern(uri));
        } else if (!strcmp(api, "mongoc_uri_get_read_prefs_t")) {
            report_mode(out, mongoc_uri_get_read_prefs_t(uri));
        } else if (!strcmp(api, "mongoc_uri_set_read_concern") && slot->read) {
            mongoc_uri_set_read_concern(uri, slot->read);
        } else if (!strcmp(api, "mongoc_uri_set_write_concern") && slot->write) {
            mongoc_uri_set_write_concern(uri, slot->write);
        } else if (!strcmp(api, "mongoc_uri_set_read_prefs_t") && slot->prefs) {
            mongoc_uri_set_read_prefs_t(uri, slot->prefs);
        } else {
            exit(2);
        }
        return;
    }
    if (!strcmp(owner, "client")) {
        if (!client) {
            exit(2);
        }
        if (!strcmp(api, "mongoc_client_get_read_concern")) {
            report_level(out, mongoc_client_get_read_concern(client));
        } else if (!strcmp(api, "mongoc_client_get_write_concern")) {
            report_w(out, mongoc_client_get_write_concern(client));
        } else if (!strcmp(api, "mongoc_client_get_read_prefs")) {
            report_mode(out, mongoc_client_get_read_prefs(client));
        } else if (!strcmp(api, "mongoc_client_set_read_concern") && slot->read) {
            mongoc_client_set_read_concern(client, slot->read);
        } else if (!strcmp(api, "mongoc_client_set_write_concern") && slot->write) {
            mongoc_client_set_write_concern(client, slot->write);
        } else if (!strcmp(api, "mongoc_client_set_read_prefs") && slot->prefs) {
            mongoc_client_set_read_prefs(client, slot->prefs);
        } else {
            exit(2);
        }
        return;
    }
    if (!strcmp(owner, "database")) {
        if (!slot->database) {
            exit(2);
        }
        if (!strcmp(api, "mongoc_database_get_read_concern")) {
            report_level(out, mongoc_database_get_read_concern(slot->database));
        } else if (!strcmp(api, "mongoc_database_get_write_concern")) {
            report_w(out, mongoc_database_get_write_concern(slot->database));
        } else if (!strcmp(api, "mongoc_database_get_read_prefs")) {
            report_mode(out, mongoc_database_get_read_prefs(slot->database));
        } else if (!strcmp(api, "mongoc_database_set_read_concern") && slot->read) {
            mongoc_database_set_read_concern(slot->database, slot->read);
        } else if (!strcmp(api, "mongoc_database_set_write_concern") && slot->write) {
            mongoc_database_set_write_concern(slot->database, slot->write);
        } else if (!strcmp(api, "mongoc_database_set_read_prefs") && slot->prefs) {
            mongoc_database_set_read_prefs(slot->database, slot->prefs);
        } else {
            exit(2);
        }
        return;
    }
    if (!strcmp(owner, "collection")) {
        if (!slot->collection) {
            exit(2);
        }
        if (!strcmp(api, "mongoc_collection_get_read_concern")) {
            report_level(out, mongoc_collection_get_read_concern(slot->collection));
        } else if (!strcmp(api, "mongoc_collection_get_write_concern")) {
            report_w(out, mongoc_collection_get_write_concern(slot->collection));
        } else if (!strcmp(api, "mongoc_collection_get_read_prefs")) {
            report_mode(out, mongoc_collection_get_read_prefs(slot->collection));
        } else if (!strcmp(api, "mongoc_collection_set_read_concern") && slot->read) {
            mongoc_collection_set_read_concern(slot->collection, slot->read);
        } else if (!strcmp(api, "mongoc_collection_set_write_concern") && slot->write) {
            mongoc_collection_set_write_concern(slot->collection, slot->write);
        } else if (!strcmp(api, "mongoc_collection_set_read_prefs") && slot->prefs) {
            mongoc_collection_set_read_prefs(slot->collection, slot->prefs);
        } else {
            exit(2);
        }
        return;
    }
    exit(2);
}

static bool command(const char *api, settings_slot_t *slot, mongoc_client_t *client,
                    const bson_t *req, bson_t *out) {
    bson_t body, opts, reply;
    bson_error_t error = {0};
    bool ok;
    subdoc(req, "command", &body);
    subdoc(req, "opts", &opts);
    if (!strcmp(api, "mongoc_client_command_with_opts")) {
        ok = mongoc_client_command_with_opts(client, text(req, "database"), &body, NULL, &opts, &reply, &error);
    } else if (!strcmp(api, "mongoc_database_command_with_opts") && slot->database) {
        ok = mongoc_database_command_with_opts(slot->database, &body, NULL, &opts, &reply, &error);
    } else if (!strcmp(api, "mongoc_collection_command_with_opts") && slot->collection) {
        ok = mongoc_collection_command_with_opts(slot->collection, &body, NULL, &opts, &reply, &error);
    } else if (!strcmp(api, "mongoc_client_read_command_with_opts")) {
        ok = mongoc_client_read_command_with_opts(client, text(req, "database"), &body, NULL,
            &opts, &reply, &error);
    } else if (!strcmp(api, "mongoc_client_write_command_with_opts")) {
        ok = mongoc_client_write_command_with_opts(client, text(req, "database"), &body,
            &opts, &reply, &error);
    } else if (!strcmp(api, "mongoc_client_read_write_command_with_opts")) {
        ok = mongoc_client_read_write_command_with_opts(client, text(req, "database"), &body, NULL,
            &opts, &reply, &error);
    } else if (!strcmp(api, "mongoc_database_read_command_with_opts") && slot->database) {
        ok = mongoc_database_read_command_with_opts(slot->database, &body, NULL,
            &opts, &reply, &error);
    } else if (!strcmp(api, "mongoc_database_write_command_with_opts") && slot->database) {
        ok = mongoc_database_write_command_with_opts(slot->database, &body,
            &opts, &reply, &error);
    } else if (!strcmp(api, "mongoc_database_read_write_command_with_opts") && slot->database) {
        ok = mongoc_database_read_write_command_with_opts(slot->database, &body, NULL,
            &opts, &reply, &error);
    } else if (!strcmp(api, "mongoc_collection_read_command_with_opts") && slot->collection) {
        ok = mongoc_collection_read_command_with_opts(slot->collection, &body, NULL,
            &opts, &reply, &error);
    } else if (!strcmp(api, "mongoc_collection_write_command_with_opts") && slot->collection) {
        ok = mongoc_collection_write_command_with_opts(slot->collection, &body,
            &opts, &reply, &error);
    } else if (!strcmp(api, "mongoc_collection_read_write_command_with_opts") && slot->collection) {
        ok = mongoc_collection_read_write_command_with_opts(slot->collection, &body, NULL,
            &opts, &reply, &error);
    } else {
        exit(2);
    }
    BSON_APPEND_DOCUMENT(out, "reply", &reply);
    if (!ok && bson_has_field(req, "methodCommand")) {
        bson_t issue;
        BSON_APPEND_DOCUMENT_BEGIN(out, "error", &issue);
        BSON_APPEND_UTF8(&issue, "domain", error.domain == MONGOC_ERROR_COMMAND ? "command" : "other");
        BSON_APPEND_BOOL(&issue, "invalidArgument", error.code == MONGOC_ERROR_COMMAND_INVALID_ARG);
        BSON_APPEND_UTF8(&issue, "message", error.message);
        bson_append_document_end(out, &issue);
    } else if (!ok) {
        BSON_APPEND_UTF8(out, "error", error.message);
    }
    bson_destroy(&reply);
    bson_destroy(&opts);
    bson_destroy(&body);
    return ok;
}

bool invoke_owner(mongoc_client_t *client, mongoc_uri_t **uri, settings_slot_t slots[2],
                  const bson_t *req, bson_t *out) {
    if (bson_has_field(req, "methodCommand")) {
        settings_slot_t local = {0};
        const char *db = text(req, "database");
        if (strcmp(db, "contract") || bson_has_field(req, "owner")) exit(2);
        local.database = mongoc_client_get_database(client, db);
        local.collection = mongoc_database_get_collection(local.database, text(req, "collection"));
        bool ok = command(text(req, "api"), &local, client, req, out);
        mongoc_collection_destroy(local.collection);
        mongoc_database_destroy(local.database);
        BSON_APPEND_BOOL(out, "success", ok);
        return true;
    }
    if (!bson_has_field(req, "owner")) {
        return false;
    }
    bson_iter_t it;
    if (!bson_iter_init_find(&it, req, "settingsSlot") || !BSON_ITER_HOLDS_INT32(&it) ||
        bson_iter_int32(&it) < 0 || bson_iter_int32(&it) > 1) {
        exit(2);
    }
    settings_slot_t *slot = &slots[bson_iter_int32(&it)];
    const char *api = text(req, "api");
    bool ok = true;
    if (bson_has_field(req, "command")) {
        ok = command(api, slot, client, req, out);
    } else if (!strcmp(api, "mongoc_uri_destroy") && *uri) {
        mongoc_uri_destroy(*uri);
        *uri = NULL;
    } else if (!strcmp(api, "mongoc_uri_get_database") && *uri) {
        report_string(out, mongoc_uri_get_database(*uri));
    } else if (!strcmp(api, "mongoc_uri_set_database") && *uri) {
        ok = mongoc_uri_set_database(*uri, text(req, "name"));
    } else if (!strcmp(api, "mongoc_client_get_default_database") && !slot->database) {
        slot->database = mongoc_client_get_default_database(client);
        BSON_APPEND_BOOL(out, "found", slot->database != NULL);
    } else if (!strcmp(api, "mongoc_client_get_database") && !slot->database) {
        slot->database = mongoc_client_get_database(client, text(req, "name"));
        ok = slot->database != NULL;
    } else if (!strcmp(api, "mongoc_database_copy") && slot->database && !slots[1].database) {
        slots[1].database = mongoc_database_copy(slot->database);
        ok = slots[1].database != NULL;
    } else if (!strcmp(api, "mongoc_database_get_name") && slot->database) {
        report_string(out, mongoc_database_get_name(slot->database));
    } else if (!strcmp(api, "mongoc_database_destroy") && slot->database) {
        mongoc_database_destroy(slot->database);
        slot->database = NULL;
    } else if (!strcmp(api, "mongoc_database_get_collection") && slot->database && !slot->collection) {
        slot->collection = mongoc_database_get_collection(slot->database, text(req, "name"));
        ok = slot->collection != NULL;
    } else if (!strcmp(api, "mongoc_client_get_collection") && !slot->collection) {
        slot->collection = mongoc_client_get_collection(client, text(req, "database"), text(req, "name"));
        ok = slot->collection != NULL;
    } else if (!strcmp(api, "mongoc_collection_copy") && slot->collection && !slots[1].collection) {
        slots[1].collection = mongoc_collection_copy(slot->collection);
        ok = slots[1].collection != NULL;
    } else if (!strcmp(api, "mongoc_collection_get_name") && slot->collection) {
        report_string(out, mongoc_collection_get_name(slot->collection));
    } else if (!strcmp(api, "mongoc_collection_destroy") && slot->collection) {
        mongoc_collection_destroy(slot->collection);
        slot->collection = NULL;
    } else {
        policy(api, text(req, "owner"), slot, client, *uri, out);
    }
    BSON_APPEND_BOOL(out, "success", ok);
    return true;
}
