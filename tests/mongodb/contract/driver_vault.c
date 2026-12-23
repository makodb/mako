/* Private ClientEncryption histories, one client and one program per process.
 * The only KMS provider accepted by this adapter is the local provider. */
#include "driver.h"
#include <stdlib.h>
#include <string.h>

static mongoc_client_encryption_opts_t *options;
static mongoc_client_encryption_t *encryption;
static mongoc_client_encryption_datakey_opts_t *datakey;

bool vault_closed(void) {
    return !options && !encryption && !datakey;
}

static void local_provider(const bson_t *req) {
    bson_t providers, local;
    bson_iter_t it;
    bson_subtype_t subtype;
    uint32_t length;
    const uint8_t *bytes;
    subdoc(req, "providers", &providers);
    subdoc(&providers, "local", &local);
    if (bson_count_keys(&providers) != 1 || bson_count_keys(&local) != 1 ||
        !bson_iter_init_find(&it, &local, "key") || !BSON_ITER_HOLDS_BINARY(&it)) exit(2);
    bson_iter_binary(&it, &subtype, &length, &bytes);
    if (subtype != BSON_SUBTYPE_BINARY || length != 96) exit(2);
    mongoc_client_encryption_opts_set_kms_providers(options, &providers);
    bson_destroy(&local);
    bson_destroy(&providers);
}

static void key_names(const bson_t *req) {
    char *names[8];
    uint32_t count = 0;
    bson_iter_t it, list;
    if (!bson_iter_init_find(&it, req, "keyAltNames") || !BSON_ITER_HOLDS_ARRAY(&it) ||
        !bson_iter_recurse(&it, &list)) exit(2);
    while (bson_iter_next(&list)) {
        if (!BSON_ITER_HOLDS_UTF8(&list) || count == sizeof names / sizeof *names) exit(2);
        names[count++] = bson_iter_dup_utf8(&list, NULL);
    }
    if (!count) exit(2);
    mongoc_client_encryption_datakey_opts_set_keyaltnames(datakey, names, count);
    for (uint32_t i = 0; i < count; i++) bson_free(names[i]);
}

static const bson_value_t *uuid(const bson_t *req, bson_iter_t *it) {
    if (!bson_iter_init_find(it, req, "id") || !BSON_ITER_HOLDS_BINARY(it)) exit(2);
    const bson_value_t *id = bson_iter_value(it);
    if (id->value.v_binary.subtype != BSON_SUBTYPE_UUID || id->value.v_binary.data_len != 16) exit(2);
    return id;
}

static bool key_command(const char *method, const bson_t *req, bson_t *out, bson_error_t *error) {
    bson_iter_t it;
    bson_t reply;
    bool ok;
    if (!strcmp(method, "get_key")) {
        ok = mongoc_client_encryption_get_key(encryption, uuid(req, &it), &reply, error);
    } else if (!strcmp(method, "get_key_by_alt_name")) {
        ok = mongoc_client_encryption_get_key_by_alt_name(encryption, text(req, "keyAltName"), &reply, error);
    } else if (!strcmp(method, "add_key_alt_name")) {
        ok = mongoc_client_encryption_add_key_alt_name(encryption, uuid(req, &it), text(req, "keyAltName"), &reply, error);
    } else if (!strcmp(method, "remove_key_alt_name")) {
        ok = mongoc_client_encryption_remove_key_alt_name(encryption, uuid(req, &it), text(req, "keyAltName"), &reply, error);
    } else if (!strcmp(method, "delete_key")) {
        ok = mongoc_client_encryption_delete_key(encryption, uuid(req, &it), &reply, error);
    } else {
        exit(2);
    }
    BSON_APPEND_DOCUMENT(out, "reply", &reply);
    bson_destroy(&reply);
    return ok;
}

void invoke_vault(mongoc_client_t *client, const bson_t *req, bson_t *out) {
    const char prefix[] = "mongoc_client_encryption_";
    const char *api = text(req, "api");
    if (strncmp(api, prefix, sizeof prefix - 1)) exit(2);
    const char *method = api + sizeof prefix - 1;
    bson_error_t error = {0};
    bool ok = true;
    if (!strcmp(method, "opts_new") && vault_closed()) {
        options = mongoc_client_encryption_opts_new();
        ok = options != NULL;
    } else if (!strcmp(method, "opts_destroy") && options) {
        mongoc_client_encryption_opts_destroy(options);
        options = NULL;
    } else if (options && !encryption) {
        if (!strcmp(method, "opts_set_keyvault_client")) {
            mongoc_client_encryption_opts_set_keyvault_client(options, client);
        } else if (!strcmp(method, "opts_set_keyvault_namespace")) {
            mongoc_client_encryption_opts_set_keyvault_namespace(options, text(req, "database"), text(req, "collection"));
        } else if (!strcmp(method, "opts_set_kms_providers")) {
            local_provider(req);
        } else if (!strcmp(method, "new")) {
            encryption = mongoc_client_encryption_new(options, &error);
            ok = encryption != NULL;
        } else {
            exit(2);
        }
    } else if (!encryption || options) {
        exit(2);
    } else if (!strcmp(method, "datakey_opts_new") && !datakey) {
        datakey = mongoc_client_encryption_datakey_opts_new();
        ok = datakey != NULL;
    } else if (datakey) {
        if (!strcmp(method, "datakey_opts_set_keyaltnames")) {
            key_names(req);
        } else if (!strcmp(method, "create_datakey")) {
            if (strcmp(text(req, "provider"), "local")) exit(2);
            bson_value_t id = {0};
            ok = mongoc_client_encryption_create_datakey(encryption, "local", datakey, &id, &error);
            if (ok) BSON_APPEND_VALUE(out, "id", &id);
            bson_value_destroy(&id);
        } else if (!strcmp(method, "datakey_opts_destroy")) {
            mongoc_client_encryption_datakey_opts_destroy(datakey);
            datakey = NULL;
        } else {
            exit(2);
        }
    } else if (!strcmp(method, "get_keys")) {
        mongoc_cursor_t *cursor = mongoc_client_encryption_get_keys(encryption, &error);
        ok = cursor && drain(cursor, out, &error);
    } else if (!strcmp(method, "destroy")) {
        mongoc_client_encryption_destroy(encryption);
        encryption = NULL;
    } else {
        ok = key_command(method, req, out, &error);
    }
    BSON_APPEND_BOOL(out, "success", ok);
    if (!ok) BSON_APPEND_INT32(out, "error", (int32_t) error.code);
}
