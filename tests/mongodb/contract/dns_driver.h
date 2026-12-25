/* Shared inspectors for local and live DNS programs. */
#ifndef MONGODB_CONTRACT_DNS_H
#define MONGODB_CONTRACT_DNS_H

#include <mongoc/mongoc.h>
#define MONGOC_COMPILATION
#include <mongoc/mongoc-client-private.h>
#include <mongoc/mongoc-client-pool-private.h>
#include <mongoc/mongoc-host-list-private.h>
#include <mongoc/mongoc-uri-private.h>
#undef MONGOC_COMPILATION

#include <stdlib.h>
#include <string.h>
#include <unistd.h>

static const char *string(const bson_t *doc, const char *key) {
    bson_iter_t it;
    if (!bson_iter_init_find(&it, doc, key) || !BSON_ITER_HOLDS_UTF8(&it)) exit(2);
    return bson_iter_utf8(&it, NULL);
}

static bson_iter_t children(const bson_t *doc, const char *key) {
    bson_iter_t it, inner;
    if (!bson_iter_init_find(&it, doc, key) || !bson_iter_recurse(&it, &inner)) exit(2);
    return inner;
}

static void push(bson_t *array, uint32_t index, const char *value) {
    char key[16];
    const char *name;
    bson_uint32_to_string(index, &name, key, sizeof key);
    if (!BSON_APPEND_UTF8(array, name, value)) exit(2);
}

static void seeds(mongoc_topology_t *top, bson_t *out) {
    /* The public description getters exclude unknown servers. Before
     * the first scan we need the entire initial topology. */
    mc_shared_tpld ref = mc_tpld_take_ref(top);
    const mongoc_set_t *all = mc_tpld_servers_const(ref.ptr);
    bson_t array = BSON_INITIALIZER;
    for (size_t i = 0; i < all->items_len; ++i) {
        const mongoc_server_description_t *sd = mongoc_set_get_item_const(all, i);
        push(&array, (uint32_t)i, sd->host.host_and_port);
    }
    BSON_APPEND_ARRAY(out, "seeds", &array);
    bson_destroy(&array);
    mc_tpld_drop_ref(&ref);
}

static void inspect(mongoc_client_t *client, const bson_t *req, bson_t *out) {
    const mongoc_uri_t *uri = mongoc_client_get_uri(client);
    bson_t opts, parsed;
    bson_iter_t it = children(req, "options");
    BSON_APPEND_DOCUMENT_BEGIN(out, "options", &opts);
    while (bson_iter_next(&it)) {
        bson_iter_t actual;
        if (!BSON_ITER_HOLDS_UTF8(&it)) exit(2);
        const char *key = bson_iter_utf8(&it, NULL);
        const bson_t *doc = !strcmp(key, "authSource") ? mongoc_uri_get_credentials(uri) : mongoc_uri_get_options(uri);
        if (bson_iter_init_find_case(&actual, doc, mongoc_uri_canonicalize_option(key))) {
            bson_append_value(&opts, key, -1, bson_iter_value(&actual));
        }
    }
    bson_append_document_end(out, &opts);
    BSON_APPEND_DOCUMENT_BEGIN(out, "parsed", &parsed);
    it = children(req, "parsed");
    while (bson_iter_next(&it)) {
        const char *key = bson_iter_key(&it);
        const char *actual;
        if (!strcmp(key, "user")) actual = mongoc_uri_get_username(uri);
        else if (!strcmp(key, "password")) actual = mongoc_uri_get_password(uri);
        else if (!strcmp(key, "db") || !strcmp(key, "auth_database") || !strcmp(key, "defaultDatabase"))
            actual = mongoc_uri_get_database(uri);
        else exit(2);
        if (!BSON_ITER_HOLDS_UTF8(&it)) exit(2);
        BSON_APPEND_BOOL(&parsed, key, actual && !strcmp(actual, bson_iter_utf8(&it, NULL)));
    }
    bson_append_document_end(out, &parsed);
}

#endif
