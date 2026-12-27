/* Public pooled-client observations. Monitoring threads only own values
 * during callbacks, so copy the selected fields before signalling a wait. */
#include "driver.h"
#include <errno.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

struct pool_observer {
    mongoc_client_pool_t *pool;
    mongoc_client_t *administrator;
    mongoc_client_t *extra[3];
    uintptr_t returned_application;
    pthread_mutex_t lock;
    pthread_cond_t change;
    bson_t topology;
    bson_t lifecycle;
    bson_t heartbeats;
    bson_t servers;
    bson_t messages;
    bson_t started;
    uint32_t transitions;
    uint32_t notifications;
    uint32_t beats;
    uint32_t beat_starts;
    uint32_t beat_successes;
    uint32_t beat_failures;
    uint32_t awaited;
    bool any_awaited;
    uint32_t descriptions;
    uint32_t unknown;
    uint32_t from_standalone, from_unknown;
    bool compare_monitor_errors, different_errors;
    uint32_t checked_errors;
    bson_error_t first_monitor_error;
    uint32_t commands;
    bool active;
    bool observe_lifecycle;
    uint32_t copy_at;
    mongoc_topology_description_t *copies[2];
    bool x509, configured;
    bool observe_beats;
    bool signal_wait;
    bool topology_logs;
    bool monitor_recovery;
    bool observe_election;
    uint32_t primary;
    uint32_t previous_primary;
    char topology_type[64];
    command_log_t logs;
};

pool_observer_t *pool_begin(bool x509) {
    void *storage = NULL;
    if (posix_memalign(&storage, _Alignof(pool_observer_t), sizeof(pool_observer_t))) exit(2);
    pool_observer_t *state = storage;
    memset(state, 0, sizeof *state);
    state->x509 = x509;
    pthread_condattr_t attr;
    if (pthread_mutex_init(&state->lock, NULL) || pthread_condattr_init(&attr) ||
        pthread_condattr_setclock(&attr, CLOCK_MONOTONIC) || pthread_cond_init(&state->change, &attr)) exit(2);
    pthread_condattr_destroy(&attr);
    bson_init(&state->topology);
    bson_init(&state->lifecycle);
    bson_init(&state->heartbeats);
    bson_init(&state->servers);
    bson_init(&state->messages);
    bson_init(&state->started);
    state->logs.messages = &state->messages;
    return state;
}

void pool_finish(pool_observer_t *state) {
    if (state->pool || state->administrator || state->active || state->copies[0] || state->copies[1]) exit(2);
    bson_destroy(&state->topology);
    bson_destroy(&state->lifecycle);
    bson_destroy(&state->heartbeats);
    bson_destroy(&state->servers);
    bson_destroy(&state->messages);
    bson_destroy(&state->started);
    pthread_cond_destroy(&state->change);
    pthread_mutex_destroy(&state->lock);
    free(state);
}

static void append_event(bson_t *array, uint32_t index, const bson_t *row) {
    char buffer[16];
    const char *key;
    bson_uint32_to_string(index, &key, buffer, sizeof buffer);
    if (!BSON_APPEND_DOCUMENT(array, key, row)) exit(2);
}

static void topology_boundary(pool_observer_t *state, const char *name, const bson_oid_t *id) {
    bson_t row = BSON_INITIALIZER;
    BSON_APPEND_OID(&row, name, id);
    pthread_mutex_lock(&state->lock);
    append_event(&state->lifecycle, state->notifications++, &row);
    pthread_mutex_unlock(&state->lock);
    bson_destroy(&row);
}

static void topology_opening(const mongoc_apm_topology_opening_t *event) {
    bson_oid_t id;
    mongoc_apm_topology_opening_get_topology_id(event, &id);
    topology_boundary(mongoc_apm_topology_opening_get_context(event), "mongoc_apm_topology_opening_get_topology_id", &id);
}

static bool tagged_read(const mongoc_topology_description_t *copy, mongoc_read_mode_t mode) {
    mongoc_read_prefs_t *prefs = mongoc_read_prefs_new(mode);
    bson_t tags = BSON_INITIALIZER;
    BSON_APPEND_UTF8(&tags, "region", "outside-contract");
    mongoc_read_prefs_add_tag(prefs, &tags);
    bool available = mongoc_topology_description_has_readable_server(copy, prefs);
    bson_destroy(&tags);
    mongoc_read_prefs_destroy(prefs);
    return available;
}

/* Inspect both owned descriptions within a later SDAM callback. */
static void inspect_copy(pool_observer_t *state, const mongoc_topology_description_t *copy) {
    bson_t row = BSON_INITIALIZER;
    BSON_APPEND_BOOL(&row, "mongoc_topology_description_new_copy", copy != NULL);
    if (copy) {
        BSON_APPEND_UTF8(&row, "mongoc_topology_description_type", mongoc_topology_description_type(copy));
        size_t count;
        mongoc_server_description_t **members = mongoc_topology_description_get_servers(copy, &count);
        bson_t types = BSON_INITIALIZER;
        if (count > 3) exit(2);
        for (uint32_t i = 0; i < count; ++i) {
            char buffer[16];
            const char *key;
            bson_uint32_to_string(i, &key, buffer, sizeof buffer);
            BSON_APPEND_UTF8(&types, key, mongoc_server_description_type(members[i]));
        }
        mongoc_server_descriptions_destroy_all(members, count);
        BSON_APPEND_ARRAY(&row, "mongoc_topology_description_get_servers", &types);
        bson_destroy(&types);
        bson_t reads = BSON_INITIALIZER;
        mongoc_read_prefs_t *secondary = mongoc_read_prefs_new(MONGOC_READ_SECONDARY);
        BSON_APPEND_BOOL(&reads, "default", mongoc_topology_description_has_readable_server(copy, NULL));
        BSON_APPEND_BOOL(&reads, "secondary", mongoc_topology_description_has_readable_server(copy, secondary));
        mongoc_read_prefs_destroy(secondary);
        BSON_APPEND_BOOL(&reads, "taggedSecondary", tagged_read(copy, MONGOC_READ_SECONDARY));
        BSON_APPEND_BOOL(&reads, "taggedPreferred", tagged_read(copy, MONGOC_READ_SECONDARY_PREFERRED));
        BSON_APPEND_DOCUMENT(&row, "mongoc_topology_description_has_readable_server", &reads);
        bson_destroy(&reads);
        BSON_APPEND_BOOL(&row, "mongoc_topology_description_has_writable_server",
                         mongoc_topology_description_has_writable_server(copy));
    }
    append_event(&state->lifecycle, state->notifications++, &row);
    bson_destroy(&row);
}

static void topology_closed(const mongoc_apm_topology_closed_t *event) {
    pool_observer_t *state = mongoc_apm_topology_closed_get_context(event);
    if (state->copy_at) {
        pthread_mutex_lock(&state->lock);
        inspect_copy(state, state->copies[0]);
        inspect_copy(state, state->copies[1]);
        pthread_mutex_unlock(&state->lock);
        return;
    }
    bson_oid_t id;
    mongoc_apm_topology_closed_get_topology_id(event, &id);
    topology_boundary(state, "mongoc_apm_topology_closed_get_topology_id", &id);
}

static void elected_member(pool_observer_t *state, const mongoc_topology_description_t *topology) {
    const char *type = mongoc_topology_description_type(topology);
    if (strlen(type) >= sizeof state->topology_type) exit(2);
    memcpy(state->topology_type, type, strlen(type) + 1);
    size_t count = 0;
    mongoc_server_description_t **members = mongoc_topology_description_get_servers(topology, &count);
    state->primary = 0;
    for (size_t i = 0; i < count; i++) {
        if (!strcmp(mongoc_server_description_type(members[i]), "RSPrimary")) {
            if (state->primary) exit(2);
            state->primary = mongoc_server_description_id(members[i]);
        }
    }
    mongoc_server_descriptions_destroy_all(members, count);
}

static void topology_changed(const mongoc_apm_topology_changed_t *event) {
    pool_observer_t *state = mongoc_apm_topology_changed_get_context(event);
    const mongoc_topology_description_t *next = mongoc_apm_topology_changed_get_new_description(event);
    bson_t value = BSON_INITIALIZER;
    BSON_APPEND_UTF8(&value, "type", mongoc_topology_description_type(next));
    pthread_mutex_lock(&state->lock);
    append_event(&state->topology, state->transitions++, &value);
    if (state->copy_at && (state->transitions == 1 || state->transitions == state->copy_at)) {
        unsigned slot = state->transitions == 1 ? 0 : 1;
        mongoc_topology_description_t *copy = mongoc_topology_description_new_copy(next);
        if (state->copies[slot] || copy == next || (copy && copy == state->copies[0])) exit(2);
        state->copies[slot] = copy;
    }
    if (state->observe_election) elected_member(state, next);
    if (state->observe_lifecycle) {
        bson_oid_t id;
        mongoc_apm_topology_changed_get_topology_id(event, &id);
        const mongoc_topology_description_t *previous = mongoc_apm_topology_changed_get_previous_description(event);
        bson_t row = BSON_INITIALIZER;
        BSON_APPEND_OID(&row, "mongoc_apm_topology_changed_get_topology_id", &id);
        BSON_APPEND_UTF8(&row, "mongoc_apm_topology_changed_get_previous_description",
                         mongoc_topology_description_type(previous));
        BSON_APPEND_UTF8(&row, "mongoc_apm_topology_changed_get_new_description",
                         mongoc_topology_description_type(next));
        append_event(&state->lifecycle, state->notifications++, &row);
        bson_destroy(&row);
    }
    pthread_cond_signal(&state->change);
    pthread_mutex_unlock(&state->lock);
    bson_destroy(&value);
}

static void server_changed(const mongoc_apm_server_changed_t *event) {
    pool_observer_t *state = mongoc_apm_server_changed_get_context(event);
    const char *type = mongoc_server_description_type(mongoc_apm_server_changed_get_new_description(event));
    bson_t value = BSON_INITIALIZER;
    BSON_APPEND_UTF8(&value, "type", type);
    pthread_mutex_lock(&state->lock);
    append_event(&state->servers, state->descriptions++, &value);
    if (!strcmp(type, "Unknown")) {
        state->unknown++;
        if (state->compare_monitor_errors) {
            const mongoc_server_description_t *old = mongoc_apm_server_changed_get_previous_description(event);
            const char *previous = mongoc_server_description_type(old);
            if (!strcmp(previous, "Standalone")) state->from_standalone++;
            if (!strcmp(previous, "Unknown")) state->from_unknown++;
        }
    }
    pthread_cond_signal(&state->change);
    pthread_mutex_unlock(&state->lock);
    bson_destroy(&value);
}

/* Command callbacks are synchronous on the calling thread. Keep the
 * second borrower's commands with its result, independent of arrival order. */
typedef struct {
    pool_observer_t *observer;
    mongoc_client_t *client;
    const bson_t *request;
    bson_t *result;
    bson_t *events;
    uint32_t count;
    bool return_client;
    bool waiting;
    bool done;
} borrower_t;

static _Thread_local borrower_t *borrower;

static void command_started(const mongoc_apm_command_started_t *event) {
    pool_observer_t *state = mongoc_apm_command_started_get_context(event);
    pthread_mutex_lock(&state->lock);
    if (state->active) {
        bson_t command = BSON_INITIALIZER;
        BSON_APPEND_UTF8(&command, "name", mongoc_apm_command_started_get_command_name(event));
        BSON_APPEND_UTF8(&command, "database", mongoc_apm_command_started_get_database_name(event));
        BSON_APPEND_INT64(&command, "operationId", mongoc_apm_command_started_get_operation_id(event));
        if (state->observe_election) {
            BSON_APPEND_INT64(&command, "serverId", mongoc_apm_command_started_get_server_id(event));
        }
        BSON_APPEND_DOCUMENT(&command, "command", mongoc_apm_command_started_get_command(event));
        if (borrower && borrower->events) {
            append_event(borrower->events, borrower->count++, &command);
        } else {
            append_event(&state->started, state->commands++, &command);
        }
        bson_destroy(&command);
    }
    pthread_mutex_unlock(&state->lock);
}

static mongoc_structured_log_component_t component(const pool_observer_t *state) {
    return state->topology_logs ? MONGOC_STRUCTURED_LOG_COMPONENT_TOPOLOGY
                                : MONGOC_STRUCTURED_LOG_COMPONENT_SERVER_SELECTION;
}

static void BSON_CALL pool_message(const mongoc_structured_log_entry_t *entry, void *data) {
    pool_observer_t *state = data;
    if (mongoc_structured_log_entry_get_component(entry) != component(state)) return;
    pthread_mutex_lock(&state->lock);
    if (state->topology_logs || state->active) capture_entry(entry, &state->logs);
    if (state->signal_wait && state->active &&
        !strcmp(mongoc_structured_log_entry_get_message_string(entry), "Waiting for suitable server to become available")) {
        /* Tell the relay it may now deliver one genuine discovery response.
         * The ordinary log and application result are still checked separately. */
        state->signal_wait = false;
        bson_t signal = BSON_INITIALIZER;
        BSON_APPEND_BOOL(&signal, "selectionWaiting", true);
        if (fwrite(bson_get_data(&signal), 1, signal.len, stdout) != signal.len || fflush(stdout)) exit(2);
        bson_destroy(&signal);
    }
    pthread_mutex_unlock(&state->lock);
}

static void beat(pool_observer_t *state, const char *key, bool awaited, uint32_t *counter) {
    bson_t row = BSON_INITIALIZER;
    BSON_APPEND_BOOL(&row, key, awaited);
    pthread_mutex_lock(&state->lock);
    (*counter)++;
    if (awaited && counter == &state->beat_starts) state->awaited++;
    if (awaited) state->any_awaited = true;
    append_event(&state->heartbeats, state->beats++, &row);
    pthread_cond_signal(&state->change);
    pthread_mutex_unlock(&state->lock);
    bson_destroy(&row);
}

static void heartbeat_started(const mongoc_apm_server_heartbeat_started_t *event) {
    pool_observer_t *state = mongoc_apm_server_heartbeat_started_get_context(event);
    beat(state, "mongoc_apm_server_heartbeat_started_get_awaited",
         mongoc_apm_server_heartbeat_started_get_awaited(event), &state->beat_starts);
}

static void heartbeat_succeeded(const mongoc_apm_server_heartbeat_succeeded_t *event) {
    pool_observer_t *state = mongoc_apm_server_heartbeat_succeeded_get_context(event);
    beat(state, "mongoc_apm_server_heartbeat_succeeded_get_awaited",
         mongoc_apm_server_heartbeat_succeeded_get_awaited(event), &state->beat_successes);
}

static void heartbeat_failed(const mongoc_apm_server_heartbeat_failed_t *event) {
    pool_observer_t *state = mongoc_apm_server_heartbeat_failed_get_context(event);
    if (state->compare_monitor_errors) {
        bson_error_t error = {0};
        mongoc_apm_server_heartbeat_failed_get_error(event, &error);
        pthread_mutex_lock(&state->lock);
        if (state->checked_errors++ == 0) {
            state->first_monitor_error = error;
        } else {
            const bson_error_t *first = &state->first_monitor_error;
            state->different_errors = first->domain != error.domain || first->code != error.code ||
                                      strncmp(first->message, error.message, sizeof(error.message)) != 0;
        }
        pthread_mutex_unlock(&state->lock);
    }
    beat(state, "mongoc_apm_server_heartbeat_failed_get_awaited",
         mongoc_apm_server_heartbeat_failed_get_awaited(event), &state->beat_failures);
}

static bool callbacks(pool_observer_t *state) {
    mongoc_apm_callbacks_t *table = mongoc_apm_callbacks_new();
    if (state->observe_lifecycle) {
        mongoc_apm_set_topology_opening_cb(table, topology_opening);
    }
    if (state->observe_lifecycle || state->copy_at) {
        mongoc_apm_set_topology_closed_cb(table, topology_closed);
    }
    mongoc_apm_set_topology_changed_cb(table, topology_changed);
    mongoc_apm_set_server_changed_cb(table, server_changed);
    mongoc_apm_set_command_started_cb(table, command_started);
    if (state->observe_beats || state->monitor_recovery) {
        mongoc_apm_set_server_heartbeat_started_cb(table, heartbeat_started);
        mongoc_apm_set_server_heartbeat_succeeded_cb(table, heartbeat_succeeded);
        mongoc_apm_set_server_heartbeat_failed_cb(table, heartbeat_failed);
    }
    bool ok = mongoc_client_pool_set_apm_callbacks(state->pool, table, state);
    mongoc_apm_callbacks_destroy(table);
    return ok;
}

static bool logger(pool_observer_t *state) {
    mongoc_structured_log_opts_t *opts = mongoc_structured_log_opts_new();
    mongoc_structured_log_opts_set_handler(opts, pool_message, state);
    bool ok = mongoc_structured_log_opts_set_max_level_for_all_components(opts, MONGOC_STRUCTURED_LOG_LEVEL_EMERGENCY)
              && mongoc_structured_log_opts_set_max_level_for_component(
                     opts, component(state), MONGOC_STRUCTURED_LOG_LEVEL_DEBUG)
              && mongoc_structured_log_opts_set_max_document_length(opts, 16384)
              && mongoc_client_pool_set_structured_log_opts(state->pool, opts);
    mongoc_structured_log_opts_destroy(opts);
    return ok;
}

static uint32_t positive_option(const bson_t *request, const char *key, uint32_t max) {
    bson_iter_t it;
    if (!bson_iter_init_find(&it, request, key) || !BSON_ITER_HOLDS_INT32(&it) ||
        bson_iter_int32(&it) < 1 || (uint32_t)bson_iter_int32(&it) > max) exit(2);
    return (uint32_t)bson_iter_int32(&it);
}

/* The caller holds the mutex. Condition waits release it so monitor threads
 * can continue to publish events throughout the measured interval. */
static int64_t observe_interval(pool_observer_t *state, uint32_t milliseconds) {
    struct timespec start, end;
    if (clock_gettime(CLOCK_MONOTONIC, &start)) exit(2);
    struct timespec deadline = start;
    deadline.tv_sec += milliseconds / 1000;
    deadline.tv_nsec += (long)(milliseconds % 1000) * 1000000L;
    deadline.tv_sec += deadline.tv_nsec / 1000000000L;
    deadline.tv_nsec %= 1000000000L;
    int rc;
    do {
        rc = pthread_cond_timedwait(&state->change, &state->lock, &deadline);
    } while (rc == 0);
    if (rc != ETIMEDOUT || clock_gettime(CLOCK_MONOTONIC, &end)) exit(2);
    return ((int64_t)(end.tv_sec - start.tv_sec) * 1000000000LL + end.tv_nsec - start.tv_nsec) / 1000000;
}

static void capture_beats(pool_observer_t *state, const bson_t *req, bson_t *out) {
    if (bson_has_field(req, "waitMS")) {
        int64_t elapsed = observe_interval(state, positive_option(req, "waitMS", 500));
        BSON_APPEND_INT64(out, "elapsedMS", elapsed);
        BSON_APPEND_INT32(out, "heartbeatStarts", (int32_t)state->beat_starts);
    }
    /* Published heartbeat expectations allow extra events after the prefix. */
    const uint32_t limit = positive_option(req, "prefix", 4);
    bson_t prefix = BSON_INITIALIZER;
    bson_iter_t it;
    if (!bson_iter_init(&it, &state->heartbeats)) exit(2);
    for (uint32_t i = 0; i < limit && bson_iter_next(&it); ++i) {
        if (!bson_append_iter(&prefix, NULL, 0, &it)) exit(2);
    }
    if (!BSON_APPEND_ARRAY(out, "discovery", &prefix)) exit(2);
    bson_destroy(&prefix);
}

static void copy_primary(pool_observer_t *state, bson_t *result) {
    bson_t primary = BSON_INITIALIZER;
    BSON_APPEND_UTF8(&primary, "type", state->topology_type);
    BSON_APPEND_INT64(&primary, "id", state->primary);
    if (!BSON_APPEND_DOCUMENT(result, "primary", &primary)) exit(2);
    bson_destroy(&primary);
}

static bool wait_for_primary(pool_observer_t *state, const bson_t *req, bson_t *result) {
    const bool change = !strcmp(text(req, "waitFor"), "primaryChange");
    if (change != (state->previous_primary != 0) || (!change && strcmp(text(req, "waitFor"), "primary"))) exit(2);
    struct timespec deadline;
    if (clock_gettime(CLOCK_MONOTONIC, &deadline)) exit(2);
    const uint32_t ms = change ? positive_option(req, "timeoutMS", 15000) : 5000;
    deadline.tv_sec += ms / 1000;
    deadline.tv_nsec += (long)(ms % 1000) * 1000000L;
    deadline.tv_sec += deadline.tv_nsec / 1000000000L;
    deadline.tv_nsec %= 1000000000L;
    pthread_mutex_lock(&state->lock);
    bool ready = true;
    while (!state->primary || state->primary == state->previous_primary) {
        int rc = pthread_cond_timedwait(&state->change, &state->lock, &deadline);
        if (rc == ETIMEDOUT) {
            ready = false;
            break;
        }
        if (rc) exit(2);
    }
    if (change) copy_primary(state, result);
    state->active = true;
    pthread_mutex_unlock(&state->lock);
    return ready;
}

static bool wait_for_changes(pool_observer_t *state, const bson_t *request, bson_t *result) {
    if (state->observe_election) return wait_for_primary(state, request, result);
    const uint32_t count = positive_option(request, "count", 10);
    const char *name = text(request, "waitFor");
    const uint32_t *value = NULL;
    if (!strcmp(name, "topology")) value = &state->transitions;
    else if (!strcmp(name, "server")) value = &state->descriptions;
    else if (!strcmp(name, "unknown")) value = &state->unknown;
    else if (!strcmp(name, "started")) value = &state->beat_starts;
    else if (!strcmp(name, "succeeded")) value = &state->beat_successes;
    else if (!strcmp(name, "failed")) value = &state->beat_failures;
    else exit(2);
    struct timespec deadline;
    if (clock_gettime(CLOCK_MONOTONIC, &deadline)) exit(2);
    deadline.tv_sec += 10;
    pthread_mutex_lock(&state->lock);
    while (*value < count) {
        int rc = pthread_cond_timedwait(&state->change, &state->lock, &deadline);
        if (rc == ETIMEDOUT) break;
        if (rc) exit(2);
    }
    const bool ready = *value >= count;
    if (state->observe_beats && state->topology_logs) {
        if (!BSON_APPEND_ARRAY(result, "heartbeatEvents", &state->heartbeats)) exit(2);
    } else if (state->observe_beats) {
        capture_beats(state, request, result);
    } else {
        BSON_APPEND_ARRAY(result, "topologies", &state->topology);
        BSON_APPEND_ARRAY(result, "descriptions", &state->servers);
        state->active = true;
    }
    pthread_mutex_unlock(&state->lock);
    return ready;
}

static void *run_borrower(void *data) {
    borrower = data;
    pool_observer_t *state = borrower->observer;
    if (!borrower->client) {
        pthread_mutex_lock(&state->lock);
        borrower->waiting = true;
        pthread_cond_broadcast(&state->change);
        pthread_mutex_unlock(&state->lock);
        borrower->client = mongoc_client_pool_pop(state->pool);
        if (!borrower->client) exit(2);
    }
    pool_statement(borrower->client, borrower->request, borrower->result);
    if (borrower->return_client) mongoc_client_pool_push(state->pool, borrower->client);
    pthread_mutex_lock(&state->lock);
    borrower->done = true;
    pthread_cond_broadcast(&state->change);
    pthread_mutex_unlock(&state->lock);
    borrower = NULL;
    return NULL;
}

static void await_worker(pool_observer_t *state, bool *flag) {
    struct timespec deadline;
    if (clock_gettime(CLOCK_MONOTONIC, &deadline)) exit(2);
    deadline.tv_sec += 10;
    pthread_mutex_lock(&state->lock);
    while (!*flag) {
        if (pthread_cond_timedwait(&state->change, &state->lock, &deadline)) exit(2);
    }
    pthread_mutex_unlock(&state->lock);
}

typedef struct {
    borrower_t job;
    pthread_barrier_t *ready;
    const char *collection;
    unsigned index;
    bool success;
} checkout_t;

static void *checkout_worker(void *arg) {
    checkout_t *work = arg;
    borrower = &work->job;
    mongoc_client_pool_t *pool = borrower->observer->pool;
    int rc = pthread_barrier_wait(work->ready);
    if (rc && rc != PTHREAD_BARRIER_SERIAL_THREAD) exit(2);
    mongoc_client_t *client = mongoc_client_pool_pop(pool);
    if (!client) exit(2);
    work->success = checkout_operation(client, work->collection, work->index);
    mongoc_client_pool_push(pool, client);
    borrower = NULL;
    return NULL;
}

static void checkout_trials(pool_observer_t *state, const bson_t *req, bson_t *out) {
    enum { WORKERS = 8, ROUNDS = 5 };
    const char *collection = text(req, "collection");
    if (positive_option(req, "sessionTrials", ROUNDS) != ROUNDS ||
        strcmp(collection, "session_checkout")) exit(2);
    pthread_barrier_t ready;
    if (pthread_barrier_init(&ready, NULL, WORKERS)) exit(2);
    bson_t rounds = BSON_INITIALIZER;
    pthread_mutex_lock(&state->lock);
    state->active = true;
    pthread_mutex_unlock(&state->lock);
    for (unsigned trial = 0; trial < ROUNDS; ++trial) {
        pthread_t threads[WORKERS];
        checkout_t workers[WORKERS];
        bson_t events[WORKERS], results = BSON_INITIALIZER;
        for (unsigned i = 0; i < WORKERS; ++i) {
            bson_init(&events[i]);
            workers[i] = (checkout_t){.job = {.observer = state, .events = &events[i]},
                                      .index = i, .ready = &ready, .collection = collection};
            if (pthread_create(&threads[i], NULL, checkout_worker, &workers[i])) exit(2);
        }
        for (unsigned i = 0; i < WORKERS; ++i) {
            if (pthread_join(threads[i], NULL)) exit(2);
            bson_t row = BSON_INITIALIZER;
            BSON_APPEND_BOOL(&row, "success", workers[i].success);
            BSON_APPEND_ARRAY(&row, "events", &events[i]);
            append_event(&results, i, &row);
            bson_destroy(&row);
            bson_destroy(&events[i]);
        }
        const char *key;
        char buffer[16];
        bson_uint32_to_string(trial, &key, buffer, sizeof buffer);
        BSON_APPEND_ARRAY(&rounds, key, &results);
        bson_destroy(&results);
    }
    pthread_mutex_lock(&state->lock);
    state->active = false;
    pthread_mutex_unlock(&state->lock);
    if (pthread_barrier_destroy(&ready)) exit(2);
    BSON_APPEND_ARRAY(out, "rounds", &rounds);
    bson_destroy(&rounds);
}

static void same_collection(const bson_t *request, const bson_t *other) {
    if (strcmp(text(request, "api"), text(other, "api")) ||
        strcmp(text(request, "database"), text(other, "database")) ||
        strcmp(text(request, "collection"), text(other, "collection"))) exit(2);
}

static void paired_calls(pool_observer_t *state, mongoc_client_t *first, const bson_t *request, bson_t *out) {
    if (!first || !state->monitor_recovery) exit(2);
    bson_t second, result = BSON_INITIALIZER, events = BSON_INITIALIZER;
    subdoc(request, "pairedCall", &second);
    same_collection(request, &second);
    mongoc_client_t *other = mongoc_client_pool_pop(state->pool);
    if (!other || first == other) exit(2);
    borrower_t jobs[] = {
        {.observer = state, .client = first, .request = request, .result = out},
        {.observer = state, .client = other, .request = &second, .result = &result, .events = &events},
    };
    pthread_t threads[2];
    for (int i = 0; i < 2; i++) {
        if (pthread_create(&threads[i], NULL, run_borrower, &jobs[i])) exit(2);
    }
    for (int i = 0; i < 2; i++) {
        await_worker(state, &jobs[i].done);
        if (pthread_join(threads[i], NULL)) exit(2);
    }
    mongoc_client_pool_push(state->pool, other);
    if (!BSON_APPEND_ARRAY(&result, "events", &events) || !BSON_APPEND_DOCUMENT(out, "pairedResult", &result)) exit(2);
    bson_destroy(&events);
    bson_destroy(&result);
    bson_destroy(&second);
}

/* One client is checked out. Start five blocked checkouts before letting
 * that borrower write. Publish results by worker index, not queue order. */
static void queued_calls(pool_observer_t *state, mongoc_client_t *first, const bson_t *request, bson_t *out) {
    enum { CAPACITY = 5 };
    if (!first || !state->monitor_recovery) exit(2);
    bson_t requests, replies = BSON_INITIALIZER;
    subdoc(request, "queuedCalls", &requests);
    int waiters = (int)bson_count_keys(&requests);
    const char *api = text(request, "api");
    if ((waiters != 1 && waiters != CAPACITY) || (strcmp(api, "mongoc_collection_insert_one") &&
        (waiters != 1 || strcmp(api, "mongoc_collection_find_with_opts")))) exit(2);
    mongoc_client_t *extra = mongoc_client_pool_try_pop(state->pool);
    if (extra) {
        mongoc_client_pool_push(state->pool, extra);
        exit(2);
    }
    bson_t calls[CAPACITY], results[CAPACITY], events[CAPACITY];
    pthread_t threads[CAPACITY + 1];
    borrower_t jobs[CAPACITY + 1] = {
        {.observer = state, .client = first, .request = request, .result = out, .return_client = true},
    };
    for (int i = 0; i < waiters; i++) {
        char buffer[16];
        const char *key;
        bson_uint32_to_string((uint32_t)i, &key, buffer, sizeof buffer);
        subdoc(&requests, key, &calls[i]);
        same_collection(request, &calls[i]);
        bson_init(&results[i]);
        bson_init(&events[i]);
        jobs[i + 1] = (borrower_t){.observer = state, .request = &calls[i], .result = &results[i],
                                   .events = &events[i], .return_client = true};
        if (pthread_create(&threads[i + 1], NULL, run_borrower, &jobs[i + 1])) exit(2);
    }
    int32_t ready = 0;
    for (int i = 1; i <= waiters; i++) {
        await_worker(state, &jobs[i].waiting);
        ready++;
    }
    if (pthread_create(&threads[0], NULL, run_borrower, &jobs[0])) exit(2);
    for (int i = 0; i <= waiters; i++) {
        await_worker(state, &jobs[i].done);
        if (pthread_join(threads[i], NULL)) exit(2);
    }
    for (int i = 0; i < waiters; i++) {
        if (!BSON_APPEND_ARRAY(&results[i], "events", &events[i])) exit(2);
        append_event(&replies, (uint32_t)i, &results[i]);
        bson_destroy(&events[i]);
        bson_destroy(&results[i]);
        bson_destroy(&calls[i]);
    }
    BSON_APPEND_INT32(out, "checkoutStarts", ready);
    if (!BSON_APPEND_ARRAY(out, "queuedResults", &replies)) exit(2);
    bson_destroy(&replies);
    bson_destroy(&requests);
}

/* Keep the observer pool running while a separate client changes roles. */
static bool election_control(pool_observer_t *state, const char *uri, const bson_t *req, bson_t *out) {
    if (!state->observe_election || strcmp(text(req, "api"), "mongoc_client_command_simple") ||
        strcmp(text(req, "database"), "admin")) exit(2);
    if (!state->administrator) state->administrator = mongoc_client_new(uri);
    if (!state->administrator) exit(2);
    bson_t command, reply;
    subdoc(req, "command", &command);
    bson_iter_t it;
    if (!bson_iter_init_find(&it, req, "secondary") || !BSON_ITER_HOLDS_BOOL(&it)) exit(2);
    const bool secondary = bson_iter_bool(&it);
    if (!bson_has_field(&command, secondary ? "replSetFreeze" : "replSetStepDown")) exit(2);
    mongoc_read_prefs_t *prefs = mongoc_read_prefs_new(secondary ? MONGOC_READ_SECONDARY : MONGOC_READ_PRIMARY);
    bson_error_t error = {0};
    bool ok = mongoc_client_command_simple(state->administrator, "admin", &command, prefs, &reply, &error);
    BSON_APPEND_DOCUMENT(out, "reply", &reply);
    if (!ok) BSON_APPEND_UTF8(out, "error", error.message);
    mongoc_read_prefs_destroy(prefs);
    bson_destroy(&reply);
    bson_destroy(&command);
    return ok;
}

/* Slot 1 owns the application calls. Other clients stay checked out
 * until their own explicit push. Never emit a pointer as an observation. */
static bool borrower_call(pool_observer_t *state, mongoc_client_t **application, const bson_t *req, bson_t *out) {
    uint32_t number = positive_option(req, "poolSlot", 4);
    mongoc_client_t **slot = number == 1 ? application : &state->extra[number - 2];
    const char *api = text(req, "api");
    bool ok;
    if (!strcmp(api, "mongoc_client_pool_try_pop") && !*slot) {
        mongoc_client_t *client = mongoc_client_pool_try_pop(state->pool);
        if (client) {
            if (client == *application) exit(2);
            for (size_t i = 0; i < 3; ++i) if (client == state->extra[i]) exit(2);
        }
        *slot = client;
        ok = client != NULL;
        if (bson_has_field(req, "checkReturn")) {
            if (number != 1 || !state->returned_application) exit(2);
            BSON_APPEND_BOOL(out, "sameClient", (uintptr_t)client == state->returned_application);
        }
        if (number == 1) state->returned_application = 0;
    } else if (!strcmp(api, "mongoc_client_pool_push") && *slot) {
        if (number == 1) state->returned_application = (uintptr_t)*slot;
        mongoc_client_pool_push(state->pool, *slot);
        *slot = NULL;
        ok = true;
    } else {
        exit(2);
    }
    if (number == 1) {
        pthread_mutex_lock(&state->lock);
        state->active = *slot != NULL;
        pthread_mutex_unlock(&state->lock);
    }
    return ok;
}

static bool pool_api(pool_observer_t *state, const bson_t *req, bson_t *out) {
    bson_error_t error = {0};
    mongoc_server_api_t *options = read_api_options(req);
    bool ok = mongoc_client_pool_set_server_api(state->pool, options, &error);
    mongoc_server_api_destroy(options);
    if (!ok) {
        bson_t issue = BSON_INITIALIZER;
        BSON_APPEND_BOOL(&issue, "alreadySet", error.domain == MONGOC_ERROR_POOL &&
                         error.code == MONGOC_ERROR_POOL_API_ALREADY_SET);
        BSON_APPEND_BOOL(&issue, "tooLate", error.domain == MONGOC_ERROR_POOL &&
                         error.code == MONGOC_ERROR_POOL_API_TOO_LATE);
        BSON_APPEND_UTF8(&issue, "message", error.message);
        BSON_APPEND_DOCUMENT(out, "error", &issue);
        bson_destroy(&issue);
    }
    return ok;
}

bool pool_control(pool_observer_t *state, const char *uri, mongoc_client_t **client,
                  const bson_t *req, bson_t *out) {
    const char *api = text(req, "api");
    bool ok;
    if (!strcmp(api, "mongoc_client_pool_new_with_error") || !strcmp(api, "mongoc_client_pool_new")) {
        if (state->pool || *client) exit(2);
        bson_error_t error = {0};
        const bool account = state->x509 || bson_has_field(req, "monitorAccount");
        mongoc_uri_t *options = account ? account_uri(uri, req) : mongoc_uri_new_with_error(uri, &error);
        if (!options) exit(2);
        state->pool = !strcmp(api, "mongoc_client_pool_new") ? mongoc_client_pool_new(options)
            : mongoc_client_pool_new_with_error(options, &error);
        mongoc_uri_destroy(options);
        ok = state->pool != NULL;
    } else if (!strcmp(api, "mongoc_topology_description_destroy")) {
        if (state->pool || !state->copy_at || *client) exit(2);
        const char *which = text(req, "snapshot");
        if (strcmp(which, "opening") && strcmp(which, "ready")) exit(2);
        unsigned slot = !strcmp(which, "ready");
        ok = state->copies[slot] != NULL;
        mongoc_topology_description_destroy(state->copies[slot]);
        state->copies[slot] = NULL;
        BSON_APPEND_INT32(out, "remaining", (state->copies[0] != NULL) + (state->copies[1] != NULL));
    } else if (!state->pool) {
        exit(2);
    } else if (!strcmp(api, "mongoc_client_pool_set_ssl_opts")) {
        if (!state->x509 || *client || state->configured) exit(2);
        private_certificate(NULL, state->pool);
        state->configured = true;
        ok = true;
    } else if (state->x509 && (!strcmp(api, "mongoc_client_pool_pop") || !strcmp(api, "mongoc_client_pool_try_pop"))) {
        if (!state->configured || *client) exit(2);
        *client = !strcmp(api, "mongoc_client_pool_pop") ? mongoc_client_pool_pop(state->pool)
                                                        : mongoc_client_pool_try_pop(state->pool);
        ok = *client != NULL;
        pthread_mutex_lock(&state->lock);
        state->active = ok;
        pthread_mutex_unlock(&state->lock);
    } else if (bson_has_field(req, "sessionTrials")) {
        if (*client || strcmp(api, "mongoc_client_pool_pop")) exit(2);
        checkout_trials(state, req, out);
        ok = true;
    } else if (bson_has_field(req, "poolSlot")) {
        ok = borrower_call(state, client, req, out);
    } else if (!strcmp(api, "mongoc_client_pool_max_size")) {
        mongoc_client_pool_max_size(state->pool, positive_option(req, "size", 3));
        ok = true;
    } else if (!strcmp(api, "mongoc_client_pool_set_server_api")) {
        ok = pool_api(state, req, out);
    } else if (!strcmp(api, "mongoc_client_pool_set_appname")) {
        ok = mongoc_client_pool_set_appname(state->pool, text(req, "appName"));
    } else if (!strcmp(api, "mongoc_client_pool_append_metadata")) {
        const char *version = bson_has_field(req, "version") ? text(req, "version") : NULL;
        const char *platform = bson_has_field(req, "platform") ? text(req, "platform") : NULL;
        ok = mongoc_client_pool_append_metadata(state->pool, text(req, "name"), version, platform);
    } else if (bson_has_field(req, "electionControl")) {
        if (*client) exit(2);
        ok = election_control(state, uri, req, out);
    } else if (bson_has_field(req, "pairedCall")) {
        paired_calls(state, *client, req, out);
        return true;
    } else if (bson_has_field(req, "queuedCalls")) {
        queued_calls(state, *client, req, out);
        *client = NULL;
        return true;
    } else if (!strcmp(api, "mongoc_client_pool_set_error_api")) {
        ok = mongoc_client_pool_set_error_api(state->pool, MONGOC_ERROR_API_VERSION_2);
    } else if (!strcmp(api, "mongoc_client_pool_set_apm_callbacks")) {
        state->observe_lifecycle = bson_has_field(req, "observeLifecycle");
        if (bson_has_field(req, "copyAt")) {
            state->copy_at = positive_option(req, "copyAt", 4);
            if (state->observe_lifecycle || state->copy_at < 2) exit(2);
        }
        state->observe_beats = bson_has_field(req, "observeHeartbeats");
        state->monitor_recovery = bson_has_field(req, "monitorRecovery");
        state->compare_monitor_errors = bson_has_field(req, "compareMonitorErrors");
        if (state->compare_monitor_errors && !state->monitor_recovery) exit(2);
        state->observe_election = bson_has_field(req, "observeElection");
        ok = callbacks(state);
    } else if (!strcmp(api, "mongoc_client_pool_set_structured_log_opts")) {
        state->topology_logs = bson_has_field(req, "topologyLogs");
        state->signal_wait = bson_has_field(req, "signalWait");
        ok = logger(state);
    } else if (!strcmp(api, "mongoc_client_pool_pop")) {
        if (*client) exit(2);
        *client = mongoc_client_pool_pop(state->pool);
        if (bson_has_field(req, "deferWait")) {
            if (!state->observe_beats) exit(2);
            pthread_mutex_lock(&state->lock);
            state->active = true;
            pthread_mutex_unlock(&state->lock);
            ok = *client != NULL;
        } else {
            ok = *client && wait_for_changes(state, req, out);
        }
    } else if (!strcmp(api, "mongoc_client_pool_push")) {
        if (!*client) exit(2);
        ok = !state->observe_beats || wait_for_changes(state, req, out);
        pthread_mutex_lock(&state->lock);
        if (bson_has_field(req, "recordPrimary")) {
            if (!state->observe_election) exit(2);
            state->previous_primary = state->primary;
            copy_primary(state, out);
        }
        if (bson_has_field(req, "snapshotMonitor")) {
            if (!state->monitor_recovery) exit(2);
            BSON_APPEND_ARRAY(out, "descriptions", &state->servers);
            if (state->compare_monitor_errors) {
                bson_t errors;
                BSON_APPEND_DOCUMENT_BEGIN(out, "heartbeatErrors", &errors);
                BSON_APPEND_INT32(&errors, "unknownCount", (int32_t)state->unknown);
                BSON_APPEND_INT32(&errors, "fromStandalone", (int32_t)state->from_standalone);
                BSON_APPEND_INT32(&errors, "fromUnknown", (int32_t)state->from_unknown);
                BSON_APPEND_INT32(&errors, "failures", (int32_t)state->beat_failures);
                BSON_APPEND_INT32(&errors, "compared", (int32_t)state->checked_errors);
                BSON_APPEND_BOOL(&errors, "different", state->different_errors);
                bson_append_document_end(out, &errors);
            } else {
                BSON_APPEND_INT32(out, "unknownCount", (int32_t)state->unknown);
            }
            BSON_APPEND_INT32(out, "awaitedChecks", (int32_t)state->awaited);
        }
        state->active = false;
        pthread_mutex_unlock(&state->lock);
        mongoc_client_pool_push(state->pool, *client);
        *client = NULL;
    } else if (!strcmp(api, "mongoc_client_pool_destroy")) {
        if (*client) exit(2);
        for (size_t i = 0; i < 3; ++i) if (state->extra[i]) exit(2);
        if (state->administrator) {
            mongoc_client_destroy(state->administrator);
            state->administrator = NULL;
        }
        mongoc_client_pool_destroy(state->pool);
        state->pool = NULL;
        if (bson_has_field(req, "summarizeHeartbeats")) {
            if (!state->observe_beats) exit(2);
            BSON_APPEND_BOOL(out, "anyAwaited", state->any_awaited);
        }
        if ((state->observe_lifecycle || state->copy_at) && !BSON_APPEND_ARRAY(out, "discovery", &state->lifecycle))
            exit(2);
        ok = true;
    } else {
        return false;
    }
    BSON_APPEND_BOOL(out, "success", ok);
    return true;
}

void pool_collect(pool_observer_t *state, const bson_t *request, bson_t *events, bson_t *result) {
    pthread_mutex_lock(&state->lock);
    if (bson_has_field(request, "observeIntervalMS")) {
        if (!state->monitor_recovery) exit(2);
        int64_t elapsed = observe_interval(state, positive_option(request, "observeIntervalMS", 2000));
        BSON_APPEND_INT64(result, "elapsedMS", elapsed);
        if (bson_has_field(request, "failPointControl")) {
            /* The timed wait belongs to the controller. Keep the application's
             * events and logs until the next application call. */
            pthread_mutex_unlock(&state->lock);
            return;
        }
    }
    if (!bson_concat(events, &state->started)) exit(2);
    bson_reinit(&state->started);
    state->commands = 0;
    if (state->topology_logs && state->pool) {
        // Keep discovery messages across checkout and return, through teardown.
        bson_t empty = BSON_INITIALIZER;
        if (!BSON_APPEND_ARRAY(result, "logs", &empty)) exit(2);
        bson_destroy(&empty);
    } else {
        if (!BSON_APPEND_ARRAY(result, "logs", &state->messages)) exit(2);
        bson_reinit(&state->messages);
        state->logs.count = 0;
    }
    pthread_mutex_unlock(&state->lock);
}
