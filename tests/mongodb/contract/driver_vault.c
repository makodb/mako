/* Private ClientEncryption histories, one program per process.
 * The only KMS provider accepted by this adapter is the local provider. */
#include "driver.h"
#include <stdlib.h>
#include <string.h>

static mongoc_client_encryption_opts_t *options;
static mongoc_auto_encryption_opts_t *automatic;
static bool bypass;
static mongoc_client_encryption_t *encryption;
static mongoc_client_encryption_datakey_opts_t *datakey;
static mongoc_client_encryption_encrypt_opts_t *encrypt_opts;
static mongoc_client_encryption_encrypt_range_opts_t *range_opts;
static mongoc_client_encryption_rewrap_many_datakey_result_t *rewrap;

bool vault_closed(void) {
    return !automatic && !options && !encryption && !datakey && !encrypt_opts && !range_opts && !rewrap;
}

static bool local_name(const char *name) {
    return !strcmp(name, "local") || !strcmp(name, "local:name1") || !strcmp(name, "local:name2");
}

static const bson_value_t *argument(bson_iter_t *it, const bson_t *doc, const char *name) {
    if (!bson_iter_init_find(it, doc, name)) exit(2);
    return bson_iter_value(it);
}

static int32_t integer(const bson_t *doc, const char *name) {
    bson_iter_t it;
    if (!bson_iter_init_find(&it, doc, name) || !BSON_ITER_HOLDS_INT32(&it)) exit(2);
    return bson_iter_int32(&it);
}

static void local_provider(const bson_t *req) {
    bson_t providers;
    bson_iter_t entry;
    subdoc(req, "providers", &providers);
    if (bson_empty(&providers) || !bson_iter_init(&entry, &providers)) exit(2);
    while (bson_iter_next(&entry)) {
        bson_iter_t it;
        if (!local_name(bson_iter_key(&entry)) || !BSON_ITER_HOLDS_DOCUMENT(&entry) ||
            !bson_iter_recurse(&entry, &it) || !bson_iter_next(&it) || strcmp(bson_iter_key(&it), "key") ||
            !BSON_ITER_HOLDS_BINARY(&it)) exit(2);
        const bson_value_t *value = bson_iter_value(&it);
        if (value->value.v_binary.subtype != BSON_SUBTYPE_BINARY || value->value.v_binary.data_len != 96 ||
            bson_iter_next(&it)) exit(2);
    }
    if (automatic) {
        mongoc_auto_encryption_opts_set_kms_providers(automatic, &providers);
    } else {
        mongoc_client_encryption_opts_set_kms_providers(options, &providers);
    }
    bson_destroy(&providers);
}

static void invoke_queryable(mongoc_client_t *client, const bson_t *req, bson_t *out) {
    const char *api = text(req, "api");
    bson_error_t error = {0};
    bool ok = true;
    if (!automatic) {
        if (strcmp(api, "mongoc_auto_encryption_opts_new") || !vault_closed()) exit(2);
        automatic = mongoc_auto_encryption_opts_new();
        ok = automatic != NULL;
    } else if (!strcmp(api, "mongoc_auto_encryption_opts_set_keyvault_namespace")) {
        mongoc_auto_encryption_opts_set_keyvault_namespace(automatic, text(req, "database"), text(req, "collection"));
    } else if (!strcmp(api, "mongoc_auto_encryption_opts_set_kms_providers")) {
        local_provider(req);
    } else if (!strcmp(api, "mongoc_auto_encryption_opts_set_bypass_query_analysis")) {
        bson_iter_t it;
        if (!bson_iter_init_find(&it, req, "bypassQueryAnalysis") || !BSON_ITER_HOLDS_BOOL(&it) ||
            !bson_iter_bool(&it)) exit(2);
        mongoc_auto_encryption_opts_set_bypass_query_analysis(automatic, true);
        bypass = true;
    } else if (!strcmp(api, "mongoc_auto_encryption_opts_set_bypass_auto_encryption")) {
        bson_iter_t it;
        if (!bson_iter_init_find(&it, req, "bypassAutoEncryption") || !BSON_ITER_HOLDS_BOOL(&it) ||
            !bson_iter_bool(&it)) exit(2);
        mongoc_auto_encryption_opts_set_bypass_auto_encryption(automatic, true);
        bypass = true;
    } else if (!strcmp(api, "mongoc_auto_encryption_opts_set_schema_map")) {
        bson_t fields;
        subdoc(req, "schemaMap", &fields);
        mongoc_auto_encryption_opts_set_schema_map(automatic, &fields);
        bson_destroy(&fields);
    } else if (!strcmp(api, "mongoc_auto_encryption_opts_set_encrypted_fields_map")) {
        bson_t fields;
        subdoc(req, "encryptedFieldsMap", &fields);
        mongoc_auto_encryption_opts_set_encrypted_fields_map(automatic, &fields);
        bson_destroy(&fields);
    } else if (!strcmp(api, "mongoc_client_enable_auto_encryption") && bypass) {
        ok = mongoc_client_enable_auto_encryption(client, automatic, &error);
    } else if (!strcmp(api, "mongoc_auto_encryption_opts_destroy")) {
        mongoc_auto_encryption_opts_destroy(automatic);
        automatic = NULL;
        bypass = false;
    } else {
        exit(2);
    }
    BSON_APPEND_BOOL(out, "success", ok);
    if (!ok) BSON_APPEND_INT32(out, "error", (int32_t) error.code);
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

static int64_t long_argument(const bson_t *req, const char *name) {
    bson_iter_t it;
    if (!bson_iter_init_find(&it, req, name) || !BSON_ITER_HOLDS_INT64(&it)) exit(2);
    return bson_iter_int64(&it);
}

static void range_option(const char *method, const bson_t *req) {
    bson_iter_t it;
    if (!range_opts) {
        if (strcmp(method, "encrypt_range_opts_new")) exit(2);
        range_opts = mongoc_client_encryption_encrypt_range_opts_new();
        if (!range_opts) exit(2);
    } else if (!strcmp(method, "encrypt_range_opts_set_sparsity")) {
        mongoc_client_encryption_encrypt_range_opts_set_sparsity(range_opts, long_argument(req, "sparsity"));
    } else if (!strcmp(method, "encrypt_range_opts_set_trim_factor")) {
        mongoc_client_encryption_encrypt_range_opts_set_trim_factor(range_opts, integer(req, "trimFactor"));
    } else if (!strcmp(method, "encrypt_range_opts_set_precision")) {
        mongoc_client_encryption_encrypt_range_opts_set_precision(range_opts, integer(req, "precision"));
    } else if (!strcmp(method, "encrypt_range_opts_set_min")) {
        mongoc_client_encryption_encrypt_range_opts_set_min(range_opts, argument(&it, req, "min"));
    } else if (!strcmp(method, "encrypt_range_opts_set_max")) {
        mongoc_client_encryption_encrypt_range_opts_set_max(range_opts, argument(&it, req, "max"));
    } else if (!strcmp(method, "encrypt_opts_set_range_opts")) {
        mongoc_client_encryption_encrypt_opts_set_range_opts(encrypt_opts, range_opts);
    } else if (!strcmp(method, "encrypt_range_opts_destroy")) {
        mongoc_client_encryption_encrypt_range_opts_destroy(range_opts);
        range_opts = NULL;
    } else {
        exit(2);
    }
}

static bool explicit_operation(const char *method, const bson_t *req, bson_t *out, bson_error_t *error) {
    bson_iter_t it;
    bson_value_t value = {0};
    bool ok;
    if (!strcmp(method, "decrypt") && !encrypt_opts) {
        ok = mongoc_client_encryption_decrypt(encryption, argument(&it, req, "value"), &value, error);
    } else if (!strcmp(method, "encrypt") && encrypt_opts) {
        ok = mongoc_client_encryption_encrypt(encryption, argument(&it, req, "value"), encrypt_opts, &value, error);
    } else if (!strcmp(method, "encrypt_opts_new") && !encrypt_opts) {
        encrypt_opts = mongoc_client_encryption_encrypt_opts_new();
        return encrypt_opts != NULL;
    } else if (!encrypt_opts) {
        exit(2);
    } else if (!strcmp(method, "encrypt_expression")) {
        bson_t input, output;
        subdoc(req, "expression", &input);
        ok = mongoc_client_encryption_encrypt_expression(encryption, &input, encrypt_opts, &output, error);
        if (ok) BSON_APPEND_DOCUMENT(out, "value", &output);
        bson_destroy(&input);
        bson_destroy(&output);
        return ok;
    } else if (range_opts || !strcmp(method, "encrypt_range_opts_new")) {
        range_option(method, req);
        return true;
    } else if (!strcmp(method, "encrypt_opts_set_keyid")) {
        mongoc_client_encryption_encrypt_opts_set_keyid(encrypt_opts, uuid(req, &it));
        return true;
    } else if (!strcmp(method, "encrypt_opts_set_contention_factor")) {
        mongoc_client_encryption_encrypt_opts_set_contention_factor(encrypt_opts, long_argument(req, "contention"));
        return true;
    } else if (!strcmp(method, "encrypt_opts_set_query_type")) {
        mongoc_client_encryption_encrypt_opts_set_query_type(encrypt_opts, text(req, "queryType"));
        return true;
    } else if (!strcmp(method, "encrypt_opts_set_algorithm")) {
        mongoc_client_encryption_encrypt_opts_set_algorithm(encrypt_opts, text(req, "algorithm"));
        return true;
    } else if (!strcmp(method, "encrypt_opts_set_keyaltname")) {
        mongoc_client_encryption_encrypt_opts_set_keyaltname(encrypt_opts, text(req, "keyAltName"));
        return true;
    } else if (!strcmp(method, "encrypt_opts_destroy")) {
        mongoc_client_encryption_encrypt_opts_destroy(encrypt_opts);
        encrypt_opts = NULL;
        return true;
    } else {
        exit(2);
    }
    if (ok) BSON_APPEND_VALUE(out, "value", &value);
    bson_value_destroy(&value);
    return ok;
}

static bool rewrap_operation(const char *method, const bson_t *req, bson_t *out, bson_error_t *error) {
    if (!rewrap) {
        if (strcmp(method, "rewrap_many_datakey_result_new")) exit(2);
        rewrap = mongoc_client_encryption_rewrap_many_datakey_result_new();
        return rewrap != NULL;
    }
    if (!strcmp(method, "rewrap_many_datakey")) {
        const char *provider = bson_has_field(req, "provider") ? text(req, "provider") : NULL;
        if (provider && !local_name(provider)) exit(2);
        bson_t filter;
        subdoc(req, "filter", &filter);
        bool ok = mongoc_client_encryption_rewrap_many_datakey(encryption, &filter, provider, NULL, rewrap, error);
        bson_destroy(&filter);
        return ok;
    }
    if (!strcmp(method, "rewrap_many_datakey_result_get_bulk_write_result")) {
        const bson_t *reply = mongoc_client_encryption_rewrap_many_datakey_result_get_bulk_write_result(rewrap);
        if (reply) BSON_APPEND_DOCUMENT(out, "reply", reply);
        return true;
    }
    if (!strcmp(method, "rewrap_many_datakey_result_destroy")) {
        mongoc_client_encryption_rewrap_many_datakey_result_destroy(rewrap);
        rewrap = NULL;
        return true;
    }
    exit(2);
}

void invoke_vault(mongoc_client_t *client, const bson_t *req, bson_t *out) {
    if (bson_has_field(req, "queryable")) {
        invoke_queryable(client, req, out);
        return;
    }
    const char prefix[] = "mongoc_client_encryption_";
    const char *api = text(req, "api");
    if (!strcmp(api, "mongoc_usleep_default_impl")) {
        int32_t usec = integer(req, "usec");
        if (!encryption || options || datakey || encrypt_opts || rewrap || usec != 50000) exit(2);
        mongoc_usleep_default_impl(usec, NULL);
        BSON_APPEND_BOOL(out, "success", true);
        return;
    }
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
        } else if (!strcmp(method, "opts_set_key_expiration")) {
            int32_t ms = integer(req, "keyExpirationMS");
            if (ms < 0) exit(2);
            mongoc_client_encryption_opts_set_key_expiration(options, (uint64_t) ms);
        } else if (!strcmp(method, "new")) {
            encryption = mongoc_client_encryption_new(options, &error);
            ok = encryption != NULL;
        } else {
            exit(2);
        }
    } else if (!encryption || options) {
        exit(2);
    } else if (rewrap || (!datakey && !encrypt_opts && !strcmp(method, "rewrap_many_datakey_result_new"))) {
        ok = rewrap_operation(method, req, out, &error);
    } else if (encrypt_opts || (!datakey && (!strcmp(method, "encrypt_opts_new") || !strcmp(method, "decrypt")))) {
        ok = explicit_operation(method, req, out, &error);
    } else if (!strcmp(method, "datakey_opts_new") && !datakey) {
        datakey = mongoc_client_encryption_datakey_opts_new();
        ok = datakey != NULL;
    } else if (datakey) {
        if (!strcmp(method, "datakey_opts_set_masterkey")) {
            bson_t master;
            subdoc(req, "masterKey", &master);
            mongoc_client_encryption_datakey_opts_set_masterkey(datakey, &master);
            bson_destroy(&master);
        } else if (!strcmp(method, "datakey_opts_set_keyaltnames")) {
            key_names(req);
        } else if (!strcmp(method, "datakey_opts_set_keymaterial")) {
            bson_iter_t it;
            const bson_value_t *value = argument(&it, req, "keyMaterial");
            if (value->value_type != BSON_TYPE_BINARY || value->value.v_binary.subtype != BSON_SUBTYPE_BINARY) exit(2);
            mongoc_client_encryption_datakey_opts_set_keymaterial(datakey, value->value.v_binary.data,
                                                                  value->value.v_binary.data_len);
        } else if (!strcmp(method, "create_datakey")) {
            const char *label = text(req, "provider");
            if (!local_name(label)) exit(2);
            bson_value_t id = {0};
            ok = mongoc_client_encryption_create_datakey(encryption, label, datakey, &id, &error);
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
    if (!ok) {
        BSON_APPEND_INT32(out, "error", (int32_t) error.code);
        BSON_APPEND_BOOL(out, "clientEncryptionError", error.domain == MONGOC_ERROR_CLIENT_SIDE_ENCRYPTION);
        if (bson_has_field(req, "observeEncryptionError")) BSON_APPEND_UTF8(out, "message", error.message);
    }
}
