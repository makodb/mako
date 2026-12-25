/* Dedicated, single-threaded SRV observer. No server
 * selection, socket creation or native resource-record resolution. */
#include <mongoc/mongoc.h>
#define MONGOC_COMPILATION
#include <mongoc/mongoc-client-private.h>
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

static const bson_t *answer;
static bson_t *requests;
static uint32_t count;

/* libmongoc installs its default callback before either lookup. Provide
 * that symbol in this executable alone so the constructor runs as usual
 * with the published SRV/TXT data at the resolver boundary. */
bool _mongoc_client_get_rr(const char *name, mongoc_rr_type_t type, mongoc_rr_data_t *data,
                           size_t size, bool prefer_tcp, bson_error_t *error) {
    (void)size;
    (void)prefer_tcp;
    if (!answer || !requests || count > 1) exit(2);
    push(requests, count++, name);
    if (type == MONGOC_RR_SRV) {
        if (strcmp(name, string(answer, "service"))) exit(2);
        bson_iter_t it = children(answer, "records");
        data->count = 0;
        data->min_ttl = 86400;
        if (bson_has_field(answer, "mode")) {
            const char *mode = string(answer, "mode");
            if (!strcmp(mode, "timeout") || !strcmp(mode, "notFound")) {
                bson_set_error(error, MONGOC_ERROR_STREAM, MONGOC_ERROR_STREAM_NAME_RESOLUTION,
                               "%s", !strcmp(mode, "timeout") ? "Timeout" : "Name not found");
                return false;
            }
            bson_iter_t ttl;
            if (strcmp(mode, "answer") || !bson_iter_init_find(&ttl, answer, "ttl") ||
                !BSON_ITER_HOLDS_INT32(&ttl) || bson_iter_int32(&ttl) < 0) exit(2);
            data->min_ttl = (uint32_t)bson_iter_int32(&ttl);
        }
        while (bson_iter_next(&it)) {
            bson_t record;
            bson_iter_t port;
            mongoc_host_list_t host = {0};
            uint32_t length;
            const uint8_t *bytes;
            if (!BSON_ITER_HOLDS_DOCUMENT(&it)) exit(2);
            bson_iter_document(&it, &length, &bytes);
            if (!bson_init_static(&record, bytes, length) || !bson_iter_init_find(&port, &record, "port") ||
                !BSON_ITER_HOLDS_INT32(&port) || bson_iter_int32(&port) <= 0 || bson_iter_int32(&port) > 65535 ||
                !_mongoc_host_list_from_hostport_with_err(&host, mstr_cstring(string(&record, "target")),
                                                         (uint16_t)bson_iter_int32(&port), error)) exit(2);
            _mongoc_host_list_upsert(&data->hosts, &host);
            ++data->count;
        }
        if (data->count || bson_has_field(answer, "mode")) return true;
    } else if (type == MONGOC_RR_TXT) {
        if (strcmp(name, string(answer, "host"))) exit(2);
        bson_iter_t it = children(answer, "text");
        if (!bson_iter_next(&it)) return true;
        if (!BSON_ITER_HOLDS_UTF8(&it)) exit(2);
        const char *txt = bson_iter_utf8(&it, NULL);
        if (!bson_iter_next(&it)) {
            data->txt_record_opts = bson_strdup(txt);
            return true;
        }
    } else {
        exit(2);
    }
    bson_set_error(error, MONGOC_ERROR_STREAM, MONGOC_ERROR_STREAM_NAME_RESOLUTION,
                   "%s", type == MONGOC_RR_SRV ? "No SRV records" : "Multiple TXT records");
    return false;
}

static void seeds(mongoc_client_t *client, bson_t *out) {
    /* The public description getters exclude unknown servers. Before
     * the first scan we need the entire initial topology. */
    mc_shared_tpld ref = mc_tpld_take_ref(client->topology);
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

static void advance(mongoc_client_t *client, const bson_t *req, bson_t *out) {
    mongoc_topology_t *top = client->topology;
    bson_iter_t it;
    if (!bson_iter_init_find(&it, req, "sharded") || !BSON_ITER_HOLDS_BOOL(&it)) exit(2);
    if (bson_iter_bool(&it)) {
        /* The single-threaded test starts with a sharded topology and
         * no scanned descriptions. Do not modify a shared reference. */
        mongoc_topology_description_t *td = mc_tpld_unsafe_get_mutable(top);
        if (td->type != MONGOC_TOPOLOGY_UNKNOWN && td->type != MONGOC_TOPOLOGY_SHARDED) exit(2);
        td->type = MONGOC_TOPOLOGY_SHARDED;
    }
    mc_shared_tpld before = mc_tpld_take_ref(top);
    const mongoc_set_t *old = mc_tpld_servers_const(before.ptr);
    BSON_APPEND_UTF8(out, "topology", mongoc_topology_description_type(before.ptr));
    bool enabled = mongoc_topology_should_rescan_srv(top);
    bson_t log = BSON_INITIALIZER;
    if (!bson_iter_init_find(&it, req, "due") || !BSON_ITER_HOLDS_BOOL(&it)) exit(2);
    if (enabled) {
        /* Change only the elapsed time. The C driver checks the interval,
         * runs the resolver if due, and computes the new interval. */
        int64_t elapsed = bson_iter_bool(&it) ? 2 * _mongoc_topology_get_srv_polling_rescan_interval_ms(top) : 0;
        top->srv_polling_last_scan_ms = bson_get_monotonic_time() / 1000 - elapsed;
        answer = req;
        requests = &log;
        count = 0;
        mongoc_topology_rescan_srv(top);
        answer = NULL;
        requests = NULL;
    }
    BSON_APPEND_ARRAY(out, "lookups", &log);
    bson_destroy(&log);
    BSON_APPEND_BOOL(out, "enabled", enabled);
    BSON_APPEND_INT32(out, "interval", (int32_t)_mongoc_topology_get_srv_polling_rescan_interval_ms(top));
    seeds(client, out);
    mc_shared_tpld after = mc_tpld_take_ref(top);
    const mongoc_set_t *all = mc_tpld_servers_const(after.ptr);
    bool retained = true, unknown = true;
    for (size_t i = 0; i < all->items_len; ++i) {
        const mongoc_server_description_t *now = mongoc_set_get_item_const(all, i);
        bool added = true;
        for (size_t j = 0; j < old->items_len; ++j) {
            const mongoc_server_description_t *then = mongoc_set_get_item_const(old, j);
            if (!strcmp(now->host.host_and_port, then->host.host_and_port)) {
                added = false;
                if (now->id != then->id) retained = false;
            }
        }
        if (added && now->type != MONGOC_SERVER_UNKNOWN) unknown = false;
    }
    mc_tpld_drop_ref(&after);
    mc_tpld_drop_ref(&before);
    BSON_APPEND_BOOL(out, "retained", retained);
    BSON_APPEND_BOOL(out, "addedUnknown", unknown);
    size_t known;
    mongoc_server_description_t **sds = mongoc_client_get_server_descriptions(client, &known);
    BSON_APPEND_INT32(out, "known", (int32_t)known);
    mongoc_server_descriptions_destroy_all(sds, known);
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

int main(int argc, char **argv) {
    if (argc != 2 || strcmp(argv[1], "--mock")) return 2;
    mongoc_init();
    mongoc_log_set_handler(NULL, NULL);
    bson_reader_t *reader = bson_reader_new_from_fd(STDIN_FILENO, false);
    mongoc_client_t *client = NULL;
    const bson_t *req;
    bool eof = false;
    while ((req = bson_reader_read(reader, &eof))) {
        const char *api = string(req, "api");
        bson_t out = BSON_INITIALIZER, empty = BSON_INITIALIZER;
        bool success = true;
        if (!strcmp(api, "mongoc_client_new") && !client) {
            bson_t lookups = BSON_INITIALIZER;
            answer = req;
            requests = &lookups;
            count = 0;
            client = mongoc_client_new(string(req, "uri"));
            answer = NULL;
            requests = NULL;
            BSON_APPEND_ARRAY(&out, "lookups", &lookups);
            bson_destroy(&lookups);
            success = client != NULL;
            if (client) seeds(client, &out);
        } else if (client && !strcmp(api, "mongoc_client_get_server_descriptions")) {
            advance(client, req, &out);
        } else if (client && !strcmp(api, "mongoc_client_get_uri")) {
            inspect(client, req, &out);
        } else if (client && !strcmp(api, "mongoc_client_destroy")) {
            mongoc_client_destroy(client);
            client = NULL;
        } else {
            return 2;
        }
        BSON_APPEND_BOOL(&out, "success", success);
        BSON_APPEND_ARRAY(&out, "events", &empty);
        if (fwrite(bson_get_data(&out), 1, out.len, stdout) != out.len) return 2;
        bson_destroy(&out);
        bson_destroy(&empty);
    }
    if (client) mongoc_client_destroy(client);
    bson_reader_destroy(reader);
    mongoc_cleanup();
    return eof && !fflush(stdout) ? 0 : 2;
}
