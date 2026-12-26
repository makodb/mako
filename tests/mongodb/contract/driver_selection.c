/* Synthetic topology inputs, using only the pinned release's server selection test hooks. */
#include "driver.h"
#include <stdlib.h>
#include <string.h>
#define MONGOC_COMPILATION
#include <mongoc/mongoc-topology-private.h>
#undef MONGOC_COMPILATION

#include "driver_fixture.h"

static mongoc_server_description_type_t server_type(const char *type) {
    if (!strcmp(type, "RSPrimary")) return MONGOC_SERVER_RS_PRIMARY;
    if (!strcmp(type, "RSSecondary")) return MONGOC_SERVER_RS_SECONDARY;
    if (!strcmp(type, "RSGhost")) return MONGOC_SERVER_RS_GHOST;
    if (!strcmp(type, "Mongos")) return MONGOC_SERVER_MONGOS;
    if (!strcmp(type, "PossiblePrimary")) return MONGOC_SERVER_POSSIBLE_PRIMARY;
    if (!strcmp(type, "Standalone")) return MONGOC_SERVER_STANDALONE;
    if (!strcmp(type, "LoadBalancer")) return MONGOC_SERVER_LOAD_BALANCER;
    if (!strcmp(type, "Unknown")) return MONGOC_SERVER_UNKNOWN;
    exit(2);
}

static mongoc_topology_description_type_t topology_type(const char *type) {
    if (!strcmp(type, "ReplicaSetWithPrimary")) return MONGOC_TOPOLOGY_RS_WITH_PRIMARY;
    if (!strcmp(type, "ReplicaSetNoPrimary")) return MONGOC_TOPOLOGY_RS_NO_PRIMARY;
    if (!strcmp(type, "Sharded")) return MONGOC_TOPOLOGY_SHARDED;
    if (!strcmp(type, "Single")) return MONGOC_TOPOLOGY_SINGLE;
    if (!strcmp(type, "LoadBalanced")) return MONGOC_TOPOLOGY_LOAD_BALANCED;
    if (!strcmp(type, "Unknown")) return MONGOC_TOPOLOGY_UNKNOWN;
    exit(2);
}

static mongoc_read_mode_t fixture_mode(const char *mode) {
    if (!strcmp(mode, "Primary")) return MONGOC_READ_PRIMARY;
    if (!strcmp(mode, "PrimaryPreferred")) return MONGOC_READ_PRIMARY_PREFERRED;
    if (!strcmp(mode, "Secondary")) return MONGOC_READ_SECONDARY;
    if (!strcmp(mode, "SecondaryPreferred")) return MONGOC_READ_SECONDARY_PREFERRED;
    if (!strcmp(mode, "Nearest")) return MONGOC_READ_NEAREST;
    exit(2);
}

static int compare(const void *a, const void *b) {
    return strcmp(*(const char *const *)a, *(const char *const *)b);
}

static void candidates(bson_t *value, const char *key, int64_t threshold, mongoc_ss_optype_t op,
                       const mongoc_topology_description_t *td, const mongoc_read_prefs_t *prefs,
                       const mongoc_deprioritized_servers_t *ds) {
    mongoc_array_t choices;
    _mongoc_array_init(&choices, sizeof(mongoc_server_description_t *));
    mongoc_topology_description_suitable_servers(&choices, op, td, prefs, NULL, ds, threshold);
    const char *hosts[32];
    if (choices.len > 32) exit(2);
    for (size_t i = 0; i < choices.len; ++i) {
        hosts[i] = _mongoc_array_index(&choices, mongoc_server_description_t *, i)->host.host_and_port;
    }
    qsort(hosts, choices.len, sizeof(*hosts), compare);
    bson_t list = BSON_INITIALIZER;
    for (uint32_t i = 0; i < choices.len; ++i) {
        char buf[16];
        const char *index;
        bson_uint32_to_string(i, &index, buf, sizeof(buf));
        BSON_APPEND_UTF8(&list, index, hosts[i]);
    }
    BSON_APPEND_ARRAY(value, key, &list);
    bson_destroy(&list);
    _mongoc_array_destroy(&choices);
}

static void record_hello(mongoc_server_description_t *sd, int64_t sample, const int64_t *written) {
    bson_t reply = BSON_INITIALIZER;
    BSON_APPEND_DOUBLE(&reply, "ok", 1.0);
    BSON_APPEND_BOOL(&reply, "isWritablePrimary", true);
    if (written) {
        bson_t last;
        BSON_APPEND_DOCUMENT_BEGIN(&reply, "lastWrite", &last);
        BSON_APPEND_DATE_TIME(&last, "lastWriteDate", *written);
        bson_append_document_end(&reply, &last);
    }
    mongoc_server_description_handle_hello(sd, &reply, sample, NULL);
    bson_destroy(&reply);
}

static void record_clock(mongoc_server_description_t *sd, const bson_t *data, bson_t *out) {
    const int64_t delay = number(data, "delayUS");
    const int64_t sample = number(data, "sampleMS");
    const bool have_date = bson_has_field(data, "writtenMS");
    const int64_t written = have_date ? number(data, "writtenMS") : 0;
    if (delay < 0 || delay > 50000 || sample < 0 || sample > 100) exit(2);
    /* A separate earlier response makes an uncleared lastWriteDate observable. */
    const int64_t original = 123456789;
    record_hello(sd, 4, &original);
    BSON_APPEND_INT64(out, "start", bson_get_monotonic_time());
    if (delay) mongoc_usleep_default_impl(delay, NULL);
    BSON_APPEND_INT64(out, "before", bson_get_monotonic_time());
    record_hello(sd, sample, have_date ? &written : NULL);
    BSON_APPEND_INT64(out, "after", bson_get_monotonic_time());
    BSON_APPEND_INT64(out, "value", mongoc_server_description_last_update_time(sd));
    BSON_APPEND_INT64(out, "writtenMS", sd->last_write_date_ms);
}

bool selection_query(const char *api, const bson_t *req, bson_t *out) {
    bson_t data;
    if (!strcmp(api, "mongoc_server_description_last_update_time")) {
        subdoc(req, "clockFixture", &data);
        mongoc_server_description_t *sd = bson_malloc0(sizeof(*sd));
        mongoc_server_description_init(sd, "localhost:27017", 1);
        record_clock(sd, &data, out);
        mongoc_server_description_destroy(sd);
        bson_destroy(&data);
        return true;
    }
    if (!strcmp(api, "mongoc_server_description_round_trip_time")) {
        subdoc(req, "rttFixture", &data);
        mongoc_server_description_t *sd = bson_malloc0(sizeof(*sd));
        mongoc_server_description_init(sd, "localhost:27017", 1);
        if (bson_has_field(&data, "disconnect")) {
            record_hello(sd, number(&data, "previous"), NULL);
            bson_error_t error = {0};
            bson_set_error(&error, MONGOC_ERROR_STREAM, MONGOC_ERROR_STREAM_CONNECT, "test disconnect");
            mongoc_server_description_handle_hello(sd, NULL, MONGOC_RTT_UNSET, &error);
            if (bson_has_field(&data, "sample")) record_hello(sd, number(&data, "sample"), NULL);
            if (bson_has_field(&data, "subsequent")) record_hello(sd, number(&data, "subsequent"), NULL);
        } else {
            if (bson_has_field(&data, "previous")) sd->round_trip_time_msec = number(&data, "previous");
            mongoc_server_description_update_rtt(sd, number(&data, "sample"));
        }
        BSON_APPEND_INT64(out, "value", mongoc_server_description_round_trip_time(sd));
        mongoc_server_description_destroy(sd);
        bson_destroy(&data);
        return true;
    }
    if (strcmp(api, "mongoc_read_prefs_is_valid")) return false;
    subdoc(req, "selectionFixture", &data);
    mongoc_topology_description_t td;
    mongoc_topology_description_init(&td, number(&data, "heartbeat"));
    td.type = topology_type(text(&data, "topology"));
    mongoc_deprioritized_servers_t *ds = mongoc_deprioritized_servers_new();
    bson_iter_t entries = elements(&data, "servers");
    uint32_t id = 0;
    while (bson_iter_next(&entries)) {
        bson_t doc;
        view(&entries, &doc);
        mongoc_server_description_t *sd = bson_malloc0(sizeof(*sd));
        mongoc_server_description_init(sd, text(&doc, "address"), id++);
        sd->type = server_type(text(&doc, "type"));
        if (bson_has_field(&doc, "avg_rtt_ms")) {
            sd->round_trip_time_msec = number(&doc, "avg_rtt_ms");
            if (sd->round_trip_time_msec < 0 || sd->round_trip_time_msec > 1000) exit(2);
        }
        if (bson_has_field(&doc, "maxWireVersion")) sd->max_wire_version = (int32_t)number(&doc, "maxWireVersion");
        if (bson_has_field(&doc, "writtenMS")) sd->last_write_date_ms = number(&doc, "writtenMS");
        if (bson_has_field(&doc, "lastUpdateTime")) sd->last_update_time_usec = number(&doc, "lastUpdateTime") * 1000;
        if (bson_has_field(&doc, "tags")) {
            bson_t tags;
            subdoc(&doc, "tags", &tags);
            bson_destroy(&sd->tags);
            bson_copy_to(&tags, &sd->tags);
            bson_destroy(&tags);
        }
        mongoc_set_add(mc_tpld_servers(&td), sd->id, sd);
        if (bson_has_field(&doc, "deprioritized")) mongoc_deprioritized_servers_add(ds, sd);
        bson_destroy(&doc);
    }
    mongoc_read_prefs_t *prefs = mongoc_read_prefs_new(fixture_mode(text(&data, "mode")));
    bson_iter_t tags = elements(&data, "tags");
    while (bson_iter_next(&tags)) {
        bson_t tag;
        view(&tags, &tag);
        /* Like the release fixture loader, an initial empty set matches immediately. */
        if (bson_empty(&tag) && bson_empty(mongoc_read_prefs_get_tags(prefs))) {
            bson_destroy(&tag);
            break;
        }
        mongoc_read_prefs_add_tag(prefs, &tag);
        bson_destroy(&tag);
    }
    mongoc_read_prefs_set_max_staleness_seconds(prefs, number(&data, "maxSeconds"));
    bson_error_t error = {0};
    bool valid = mongoc_read_prefs_is_valid(prefs);
    BSON_APPEND_BOOL(out, "value", valid);
    bool compatible = valid && mongoc_topology_compatible(&td, prefs, &error);
    bson_t result;
    BSON_APPEND_DOCUMENT_BEGIN(out, "selection", &result);
    BSON_APPEND_BOOL(&result, "compatible", compatible);
    if (compatible) {
        mongoc_ss_optype_t op = !strcmp(text(&data, "operation"), "write") ? MONGOC_SS_WRITE : MONGOC_SS_READ;
        /* Every finite input RTT was checked above. The wide window includes every suitable server. */
        candidates(&result, "suitable", 1000, op, &td, prefs, ds);
        candidates(&result, "window", 15, op, &td, prefs, ds);
    }
    bson_append_document_end(out, &result);
    mongoc_read_prefs_destroy(prefs);
    mongoc_deprioritized_servers_destroy(ds);
    mongoc_topology_description_cleanup(&td);
    bson_destroy(&data);
    return true;
}
