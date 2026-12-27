/* Driver release test hooks. Replay only pinned inputs with no transport. */
#include "driver_fixture.h"
#include <string.h>
#include <strings.h>

#define MONGOC_COMPILATION
#include <mongoc/mongoc-client-private.h>
#include <mongoc/mongoc-client-pool-private.h>
#include <mongoc/mongoc-topology-description-apm-private.h>
#include <mongoc/mongoc-topology-private.h>
#undef MONGOC_COMPILATION

/* Same test hook as test-client-backpressure.c. Each fixture has a fresh client. */
static double upper_jitter(mongoc_jitter_source_t *source) {
    (void)source;
    return 1.0;
}

void pin_overload_jitter(mongoc_client_t *client) {
    _mongoc_client_set_jitter_source(client, _mongoc_jitter_source_new(upper_jitter));
}

static const bson_oid_t zero = {{0}};

static const mongoc_server_description_t *find_server(const mongoc_topology_description_t *td,
                                                       const char *address) {
    const mongoc_set_t *servers = mc_tpld_servers_const(td);
    for (size_t i = 0; i < servers->items_len; ++i) {
        const mongoc_server_description_t *sd = mongoc_set_get_item_const(servers, i);
        if (!strcasecmp(sd->connection_address, address)) return sd;
    }
    return NULL;
}

static void reply(mongoc_topology_t *topology, const bson_t *input) {
    bson_t hello;
    subdoc(input, "hello", &hello);
    mc_tpld_modification change = mc_tpld_modify_begin(topology);
    const mongoc_server_description_t *sd = find_server(change.new_td, text(input, "from"));
    if (sd) {
        if (bson_empty(&hello)) {
            // In the upstream fixture syntax an empty reply is a network error.
            bson_error_t error = {0};
            bson_set_error(&error, MONGOC_ERROR_STREAM, MONGOC_ERROR_STREAM_SOCKET, "synthetic disconnect");
            mongoc_topology_description_invalidate_server(change.new_td, &topology->log_and_monitor, sd->id, &error);
        } else {
            mongoc_topology_description_handle_hello(change.new_td, &topology->log_and_monitor,
                sd->id, &hello, 1, MONGOC_TOPOLOGY_DESCRIPTION_HELLO_CLUSTER_TIME_IGNORE, NULL);
        }
        mc_tpld_modify_commit(change);
    } else {
        mc_tpld_modify_drop(change);
    }
    bson_destroy(&hello);
}

static void application_error(mongoc_topology_t *topology, const bson_t *input) {
    mc_shared_tpld snapshot = mc_tpld_take_ref(topology);
    const mongoc_server_description_t *sd = find_server(snapshot.ptr, text(input, "address"));
    if (sd) {
        const char *type = text(input, "type");
        bool ready = !strcmp(text(input, "when"), "afterHandshakeCompletes");
        uint32_t generation = bson_has_field(input, "generation")
            ? (uint32_t)number(input, "generation") : mc_tpl_sd_get_generation(sd, &zero);
        _mongoc_sdam_app_error_type_t kind;
        bson_error_t error = {0};
        bson_t response;
        if (!strcmp(type, "command")) {
            kind = MONGOC_SDAM_APP_ERROR_COMMAND;
            subdoc(input, "response", &response);
        } else {
            kind = !strcmp(type, "timeout") ? MONGOC_SDAM_APP_ERROR_TIMEOUT : MONGOC_SDAM_APP_ERROR_NETWORK;
            bson_init(&response);
            if (!ready) {
                bson_t labels;
                bson_init(&labels);
                BSON_APPEND_UTF8(&labels, "0", "SystemOverloadedError");
                BSON_APPEND_ARRAY(&response, "errorLabels", &labels);
                bson_destroy(&labels);
            }
        }
        _mongoc_topology_handle_app_error(topology, sd->id, ready, kind, &response, &error, generation, &zero);
        bson_destroy(&response);
    }
    mc_tpld_drop_ref(&snapshot);
}

static void optional_number(bson_t *value, const char *key, int64_t n, int64_t absent) {
    if (n == absent) BSON_APPEND_NULL(value, key);
    else BSON_APPEND_INT64(value, key, n);
}

static void optional_oid(bson_t *value, const char *key, const bson_oid_t *id) {
    if (bson_oid_equal(id, &zero)) BSON_APPEND_NULL(value, key);
    else BSON_APPEND_OID(value, key, id);
}

static void server_state(bson_t *doc, const mongoc_server_description_t *sd) {
    BSON_APPEND_UTF8(doc, "type", mongoc_server_description_type(sd));
    if (sd->set_name) BSON_APPEND_UTF8(doc, "setName", sd->set_name);
    else BSON_APPEND_NULL(doc, "setName");
    optional_number(doc, "setVersion", sd->set_version, MONGOC_NO_SET_VERSION);
    optional_number(doc, "logicalSessionTimeoutMinutes", sd->session_timeout_minutes, MONGOC_NO_SESSIONS);
    optional_oid(doc, "electionId", &sd->election_id);
    if (bson_empty(&sd->topology_version)) BSON_APPEND_NULL(doc, "topologyVersion");
    else BSON_APPEND_DOCUMENT(doc, "topologyVersion", &sd->topology_version);
    if (sd->type == MONGOC_SERVER_LOAD_BALANCER && !sd->min_wire_version) BSON_APPEND_NULL(doc, "minWireVersion");
    else BSON_APPEND_INT32(doc, "minWireVersion", sd->min_wire_version);
    if (sd->type == MONGOC_SERVER_LOAD_BALANCER && !sd->max_wire_version) BSON_APPEND_NULL(doc, "maxWireVersion");
    else BSON_APPEND_INT32(doc, "maxWireVersion", sd->max_wire_version);
    BSON_APPEND_UTF8(doc, "error", sd->error.message);
    bson_t pool;
    BSON_APPEND_DOCUMENT_BEGIN(doc, "pool", &pool);
    BSON_APPEND_INT32(&pool, "generation", mc_tpl_sd_get_generation(sd, &zero));
    bson_append_document_end(doc, &pool);
}

static void observation(bson_t *out, const mongoc_topology_description_t *td) {
    bson_t doc, rows;
    BSON_APPEND_UTF8(out, "value", mongoc_topology_description_type(td));
    BSON_APPEND_DOCUMENT_BEGIN(out, "description", &doc);
    BSON_APPEND_BOOL(&doc, "compatible", !td->compatibility_error.domain);
    if (td->set_name) BSON_APPEND_UTF8(&doc, "setName", td->set_name);
    else BSON_APPEND_NULL(&doc, "setName");
    optional_number(&doc, "maxSetVersion", td->max_set_version, MONGOC_NO_SET_VERSION);
    optional_number(&doc, "logicalSessionTimeoutMinutes", td->session_timeout_minutes, MONGOC_NO_SESSIONS);
    optional_oid(&doc, "maxElectionId", &td->max_election_id);
    BSON_APPEND_DOCUMENT_BEGIN(&doc, "servers", &rows);
    const mongoc_set_t *servers = mc_tpld_servers_const(td);
    for (size_t i = 0; i < servers->items_len; ++i) {
        const mongoc_server_description_t *sd = mongoc_set_get_item_const(servers, i);
        bson_t state;
        BSON_APPEND_DOCUMENT_BEGIN(&rows, sd->connection_address, &state);
        server_state(&state, sd);
        bson_append_document_end(&rows, &state);
    }
    bson_append_document_end(&doc, &rows);
    bson_append_document_end(out, &doc);
}

typedef struct {
    bson_t rows;
    uint32_t count;
} capture_t;

static void record(capture_t *seen, const char *name, bson_t *detail) {
    bson_t row = BSON_INITIALIZER;
    BSON_APPEND_DOCUMENT(&row, name, detail);
    append_doc(&seen->rows, seen->count++, &row);
    bson_destroy(&row);
    bson_destroy(detail);
}

static void server_event(bson_t *detail, const char *name, const mongoc_server_description_t *sd) {
    bson_t doc;
    BSON_APPEND_DOCUMENT_BEGIN(detail, name, &doc);
    BSON_APPEND_UTF8(&doc, "address", mongoc_server_description_host(sd)->host_and_port);
    BSON_APPEND_UTF8(&doc, "type", mongoc_server_description_type(sd));
    BSON_APPEND_ARRAY(&doc, "arbiters", &sd->arbiters);
    BSON_APPEND_ARRAY(&doc, "hosts", &sd->hosts);
    BSON_APPEND_ARRAY(&doc, "passives", &sd->passives);
    if (sd->current_primary) BSON_APPEND_UTF8(&doc, "primary", sd->current_primary);
    if (sd->set_name) BSON_APPEND_UTF8(&doc, "setName", sd->set_name);
    bson_append_document_end(detail, &doc);
}

static void topology_event(bson_t *detail, const char *name, const mongoc_topology_description_t *td) {
    bson_t doc, rows;
    BSON_APPEND_DOCUMENT_BEGIN(detail, name, &doc);
    BSON_APPEND_UTF8(&doc, "topologyType", mongoc_topology_description_type(td));
    if (td->set_name) BSON_APPEND_UTF8(&doc, "setName", td->set_name);
    bson_init(&rows);
    const mongoc_set_t *servers = mc_tpld_servers_const(td);
    for (size_t i = 0; i < servers->items_len; ++i) {
        char key[16];
        snprintf(key, sizeof key, "%u", (uint32_t)i);
        server_event(&rows, key, mongoc_set_get_item_const(servers, i));
    }
    BSON_APPEND_ARRAY(&doc, "servers", &rows);
    bson_destroy(&rows);
    bson_append_document_end(detail, &doc);
}

static void on_topology_opening(const mongoc_apm_topology_opening_t *event) {
    bson_t detail = BSON_INITIALIZER;
    bson_oid_t id;
    mongoc_apm_topology_opening_get_topology_id(event, &id);
    BSON_APPEND_OID(&detail, "topologyId", &id);
    record(mongoc_apm_topology_opening_get_context(event), "topology_opening_event", &detail);
}

static void on_server_opening(const mongoc_apm_server_opening_t *event) {
    bson_t detail = BSON_INITIALIZER;
    bson_oid_t id;
    mongoc_apm_server_opening_get_topology_id(event, &id);
    BSON_APPEND_OID(&detail, "topologyId", &id);
    BSON_APPEND_UTF8(&detail, "address", mongoc_apm_server_opening_get_host(event)->host_and_port);
    record(mongoc_apm_server_opening_get_context(event), "server_opening_event", &detail);
}

static void on_server_closed(const mongoc_apm_server_closed_t *event) {
    bson_t detail = BSON_INITIALIZER;
    bson_oid_t id;
    mongoc_apm_server_closed_get_topology_id(event, &id);
    BSON_APPEND_OID(&detail, "topologyId", &id);
    BSON_APPEND_UTF8(&detail, "address", mongoc_apm_server_closed_get_host(event)->host_and_port);
    record(mongoc_apm_server_closed_get_context(event), "server_closed_event", &detail);
}

static void on_server_changed(const mongoc_apm_server_changed_t *event) {
    bson_t detail = BSON_INITIALIZER;
    bson_oid_t id;
    mongoc_apm_server_changed_get_topology_id(event, &id);
    BSON_APPEND_OID(&detail, "topologyId", &id);
    BSON_APPEND_UTF8(&detail, "address", mongoc_apm_server_changed_get_host(event)->host_and_port);
    server_event(&detail, "previousDescription", mongoc_apm_server_changed_get_previous_description(event));
    server_event(&detail, "newDescription", mongoc_apm_server_changed_get_new_description(event));
    record(mongoc_apm_server_changed_get_context(event), "server_description_changed_event", &detail);
}

static void on_topology_changed(const mongoc_apm_topology_changed_t *event) {
    bson_t detail = BSON_INITIALIZER;
    bson_oid_t id;
    mongoc_apm_topology_changed_get_topology_id(event, &id);
    BSON_APPEND_OID(&detail, "topologyId", &id);
    topology_event(&detail, "previousDescription", mongoc_apm_topology_changed_get_previous_description(event));
    topology_event(&detail, "newDescription", mongoc_apm_topology_changed_get_new_description(event));
    record(mongoc_apm_topology_changed_get_context(event), "topology_description_changed_event", &detail);
}

static bool monitor(mongoc_client_t *client, capture_t *seen) {
    mongoc_apm_callbacks_t *table = mongoc_apm_callbacks_new();
    mongoc_apm_set_topology_opening_cb(table, on_topology_opening);
    mongoc_apm_set_server_opening_cb(table, on_server_opening);
    mongoc_apm_set_server_closed_cb(table, on_server_closed);
    mongoc_apm_set_server_changed_cb(table, on_server_changed);
    mongoc_apm_set_topology_changed_cb(table, on_topology_changed);
    bool installed = mongoc_client_set_apm_callbacks(client, table, seen);
    mongoc_apm_callbacks_destroy(table);
    return installed;
}

static void replay(mongoc_topology_t *topology, const bson_t *phase) {
    bson_t item;
    bson_iter_t it = elements(phase, "replies");
    while (bson_iter_next(&it)) {
        view(&it, &item);
        reply(topology, &item);
        bson_destroy(&item);
    }
    it = elements(phase, "errors");
    while (bson_iter_next(&it)) {
        view(&it, &item);
        application_error(topology, &item);
        bson_destroy(&item);
    }
}

/* A description and its server array have separate lifetimes. */
static mongoc_topology_description_t *copy;
static mongoc_server_description_t **members;
static size_t count;
static bool have_members;

bool discovery_handles_closed(void) {
    return !copy && !have_members;
}

static bool readable(const bson_t *req) {
    if (!strcmp(text(req, "mode"), "default"))
        return mongoc_topology_description_has_readable_server(copy, NULL);
    bson_iter_t it;
    if (!bson_iter_init_find(&it, req, "tagged") || !BSON_ITER_HOLDS_BOOL(&it)) exit(2);
    mongoc_read_prefs_t *prefs = mongoc_read_prefs_new(read_mode(req));
    if (bson_iter_bool(&it)) {
        bson_t tag = BSON_INITIALIZER;
        BSON_APPEND_UTF8(&tag, "makoAbsent", "unmatched");
        mongoc_read_prefs_add_tag(prefs, &tag);
        bson_destroy(&tag);
    }
    bool ok = mongoc_topology_description_has_readable_server(copy, prefs);
    mongoc_read_prefs_destroy(prefs);
    return ok;
}

static bool topology_query(const char *api, const bson_t *req, bson_t *out) {
    if (!strcmp(api, "mongoc_server_descriptions_destroy_all") && have_members) {
        mongoc_server_descriptions_destroy_all(members, count);
        members = NULL;
        count = 0;
        have_members = false;
        return true;
    }
    if (!copy) return false;
    if (!strcmp(api, "mongoc_topology_description_type")) {
        BSON_APPEND_UTF8(out, "value", mongoc_topology_description_type(copy));
    } else if (!strcmp(api, "mongoc_topology_description_has_readable_server")) {
        BSON_APPEND_BOOL(out, "value", readable(req));
    } else if (!strcmp(api, "mongoc_topology_description_has_writable_server")) {
        BSON_APPEND_BOOL(out, "value", mongoc_topology_description_has_writable_server(copy));
    } else if (!strcmp(api, "mongoc_topology_description_get_servers") && !have_members) {
        members = mongoc_topology_description_get_servers(copy, &count);
        have_members = true;
        bson_t rows = BSON_INITIALIZER;
        for (size_t i = 0; i < count; ++i) {
            bson_t row = BSON_INITIALIZER;
            BSON_APPEND_UTF8(&row, "address", mongoc_server_description_host(members[i])->host_and_port);
            BSON_APPEND_UTF8(&row, "type", mongoc_server_description_type(members[i]));
            append_doc(&rows, (uint32_t)i, &row);
            bson_destroy(&row);
        }
        BSON_APPEND_ARRAY(out, "value", &rows);
        bson_destroy(&rows);
    } else if (!strcmp(api, "mongoc_topology_description_destroy")) {
        mongoc_topology_description_destroy(copy);
        copy = NULL;
    } else return false;
    return true;
}

/* Read the settings of an unopened client or an empty pool. No checkout,
 * monitor start, simulated server reply or wall-clock inference is involved. */
static bool initial_settings(const char *api, const bson_t *req, bson_t *out) {
    const bool pooled = !strcmp(api, "mongoc_client_pool_new");
    const bool parse = !strcmp(api, "mongoc_uri_new");
    if (!pooled && !parse && strcmp(api, "mongoc_client_new_from_uri")) return false;
    const char *address = text(req, "initialSettings");
    static const char base[] = "mongodb://127.0.0.1/";
    if (strncmp(address, base, sizeof base - 1)) return false;
    mongoc_uri_t *uri = mongoc_uri_new(address);
    if (parse) {
        bool ok = BSON_APPEND_BOOL(out, "value", uri != NULL);
        if (uri) mongoc_uri_destroy(uri);
        return ok;
    }
    if (!uri) return false;
    mongoc_client_pool_t *pool = pooled ? mongoc_client_pool_new(uri) : NULL;
    mongoc_client_t *client = pooled ? NULL : mongoc_client_new_from_uri(uri);
    mongoc_uri_destroy(uri);
    if (!pool && !client) return false;
    mongoc_topology_t *topology = pool ? _mongoc_client_pool_get_topology(pool) : client->topology;
    mc_shared_tpld snapshot = mc_tpld_take_ref(topology);
    bson_t value = BSON_INITIALIZER;
    BSON_APPEND_BOOL(&value, "single", topology->single_threaded);
    BSON_APPEND_BOOL(&value, "tryOnce", topology->server_selection_try_once);
    BSON_APPEND_INT64(&value, "heartbeatMS", snapshot.ptr->heartbeat_msec);
    BSON_APPEND_INT64(&value, "minimumMS", topology->min_heartbeat_frequency_msec);
    BSON_APPEND_INT64(&value, "thresholdMS", topology->local_threshold_msec);
    BSON_APPEND_INT64(&value, "selectionMS", topology->server_selection_timeout_msec);
    BSON_APPEND_INT64(&value, "connectMS", topology->connect_timeout_msec);
    if (client) BSON_APPEND_INT64(&value, "socketMS", client->cluster.socketcheckintervalms);
    mc_tpld_drop_ref(&snapshot);
    bool ok = BSON_APPEND_DOCUMENT(out, "value", &value);
    bson_destroy(&value);
    if (pool) mongoc_client_pool_destroy(pool);
    if (client) mongoc_client_destroy(client);
    return ok;
}

bool discovery_query(const char *api, const bson_t *req, bson_t *out) {
    if (bson_has_field(req, "initialSettings")) return initial_settings(api, req, out);
    if (bson_has_field(req, "topologyProbe")) return topology_query(api, req, out);
    if (!discovery_handles_closed()) return false;
    bool owned = !strcmp(api, "mongoc_topology_description_new_copy");
    bool watching = !strcmp(api, "mongoc_client_set_apm_callbacks");
    if (!watching && !owned && strcmp(api, "mongoc_topology_description_type")) return false;
    bson_t fixture;
    subdoc(req, "discoveryFixture", &fixture);
    mongoc_log_set_handler(NULL, NULL);
    mongoc_client_t *client = mongoc_client_new(text(&fixture, "uri"));
    if (!client) return false;
    capture_t seen = {0};
    bson_init(&seen.rows);
    if (watching) BSON_APPEND_BOOL(out, "value", monitor(client, &seen));
    mc_tpld_modification change = mc_tpld_modify_begin(client->topology);
    _mongoc_topology_description_monitor_opening(change.new_td, &client->topology->log_and_monitor);
    mc_tpld_modify_commit(change);

    bson_iter_t it = elements(&fixture, "phases");
    bool first = true;
    while (bson_iter_next(&it)) {
        // Report exactly the final phase. Opening events belong to phase one.
        if (!first) {
            bson_reinit(&seen.rows);
            seen.count = 0;
        }
        bson_t phase;
        view(&it, &phase);
        replay(client->topology, &phase);
        bson_destroy(&phase);
        first = false;
    }
    if (watching) {
        BSON_APPEND_ARRAY(out, "changes", &seen.rows);
    } else {
        mc_shared_tpld snapshot = mc_tpld_take_ref(client->topology);
        if (owned) {
            copy = mongoc_topology_description_new_copy(snapshot.ptr);
            BSON_APPEND_BOOL(out, "value", copy != NULL);
        } else {
            observation(out, snapshot.ptr);
        }
        mc_tpld_drop_ref(&snapshot);
    }
    mongoc_client_destroy(client);
    bson_destroy(&fixture);
    bson_destroy(&seen.rows);
    return true;
}
