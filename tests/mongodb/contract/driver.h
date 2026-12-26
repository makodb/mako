#ifndef MAKO_CONTRACT_DRIVER_H
#define MAKO_CONTRACT_DRIVER_H

#include <mongoc/mongoc.h>
#include <stdio.h>

void append_doc(bson_t *array, uint32_t index, const bson_t *doc);

typedef struct {
    mongoc_apm_callbacks_t *table;
    const mongoc_host_list_t *host;
    bson_t *started;
    bson_t *events;
    bson_t *discovery;
    uint32_t discovery_count;
    bool discovery_ids;
    uint32_t count;
    uint32_t starts;
} command_probe_t;

bool invoke_apm(mongoc_client_t *client, command_probe_t *probe, const bson_t *req, bson_t *output);

typedef struct {
    mongoc_structured_log_opts_t *options;
    bson_t *messages;
    uint32_t count;
    bool installed;
} command_log_t;

bool invoke_logging(mongoc_client_t *client, command_log_t *probe, const bson_t *req, bson_t *out);
void BSON_CALL capture_entry(const mongoc_structured_log_entry_t *entry, void *data);

typedef struct pool_observer pool_observer_t;
mongoc_server_api_t *read_api_options(const bson_t *req);
void invoke_generic(mongoc_client_t *client, const bson_t *req, bson_t *out);
bool selection_query(const char *api, const bson_t *req, bson_t *out);
bool discovery_query(const char *api, const bson_t *req, bson_t *out);
bool discovery_handles_closed(void);
pool_observer_t *pool_begin(bool x509);
void observe_identities(const char *base, const bson_t *req, bson_t *out);
mongoc_uri_t *account_uri(const char *base, const bson_t *req);
void private_certificate(mongoc_client_t *client, mongoc_client_pool_t *pool);
bool pool_control(pool_observer_t *state, const char *uri, mongoc_client_t **client,
                  const bson_t *req, bson_t *out);
void pool_collect(pool_observer_t *state, const bson_t *request, bson_t *events, bson_t *result);
void pool_finish(pool_observer_t *state);
void pool_statement(mongoc_client_t *client, const bson_t *request, bson_t *result);
bool checkout_operation(mongoc_client_t *client, const char *name, unsigned index);

typedef struct {
    mongoc_optional_t flag;
    bool initialized;
    mongoc_server_api_t *server_api;
    mongoc_find_and_modify_opts_t *modify;
    mongoc_index_model_t *index_model;
    mongoc_transaction_opt_t *txn;
    mongoc_session_opt_t *session_opts;
    mongoc_read_concern_t *read;
    mongoc_read_prefs_t *prefs;
    mongoc_write_concern_t *write;
    mongoc_database_t *database;
    mongoc_collection_t *collection;
} settings_slot_t;

bool invoke_settings(mongoc_client_t *client, settings_slot_t slots[2],
                     const bson_t *req, bson_t *output);
void destroy_settings(settings_slot_t slots[2]);
bool observe_modify(const char *api, settings_slot_t *slot, const bson_t *req, bson_t *out);
bool owns_namespaces(const settings_slot_t slots[2]);
const char *read_mode_name(mongoc_read_mode_t mode);
mongoc_read_mode_t read_mode(const bson_t *req);
settings_slot_t *requested_slot(settings_slot_t slots[2], const bson_t *req, const char *key);
bool observe_session_options(const char *api, settings_slot_t slots[2], settings_slot_t *slot,
                             const bson_t *req, bson_t *out);
void transaction_value(mongoc_transaction_opt_t *txn, bson_t *out);
void invoke_callback(mongoc_client_session_t *session, const mongoc_transaction_opt_t *opts,
                     const bson_t *request, bson_t *out);
bool invoke_owner(mongoc_client_t *client, mongoc_uri_t **uri, settings_slot_t slots[2],
                  const bson_t *req, bson_t *out);
bool observe_policy(const char *api, settings_slot_t *slot, settings_slot_t *copy,
                    const bson_t *req, bson_t *out);

typedef struct {
    mongoc_server_description_t *current;
    mongoc_server_description_t *copy;
    mongoc_server_description_t **array;
    size_t count;
    bool have_array;
    uint32_t id;
} description_state_t;

bool invoke_description(mongoc_client_t *client, description_state_t *state,
                        const bson_t *req, bson_t *output);
void destroy_descriptions(description_state_t *state);

typedef struct {
    mongoc_stream_t *handle;
    FILE *file;
    int descriptor;
    bool source;
} caller_stream_t;

typedef struct {
    mongoc_gridfs_bucket_t *bucket;
    mongoc_stream_t *stream;
    mongoc_stream_t *file_base; /* Borrowed while the file stream is alive. */
    mongoc_gridfs_t *legacy;
    mongoc_gridfs_file_list_t *list;
    mongoc_gridfs_file_t *file;
    caller_stream_t caller;
    bson_value_t generated_id;
    bool upload;
} grid_state_t;

void destroy_caller(caller_stream_t *caller);
bool invoke_copy(grid_state_t *grid, const bson_t *req, bson_t *out, bson_error_t *err);
bool invoke_partial(grid_state_t *grid, const bson_t *req, bson_t *out, bson_error_t *err);
bool invoke_file_api(grid_state_t *grid, const bson_t *req, bson_t *out, bson_error_t *err);
bool invoke_file_stream(grid_state_t *grid, const bson_t *req, bson_t *out);
bool invoke_grid(mongoc_client_t *client, grid_state_t *grid, const bson_t *req, bson_t *output);
void destroy_grid(grid_state_t *grid);

const char *text(const bson_t *req, const char *name);
void oidc_collect(bson_t *events, const bson_t *req);
bool oidc_closed(void);
void invoke_oidc(mongoc_client_t *client, const bson_t *req, bson_t *out);
int driver_uri_main(const char *mode);
int driver_runtime_main(const char *mode);
bool library_query(const char *api, const bson_t *req, bson_t *out);
bool library_closed(void);
bool crypto_option(const char *api, const bson_t *req, bson_t *out);
bool crypto_options_closed(void);
int driver_bson_time_main(void);
int driver_bson_vectors_main(void);
int driver_bson_prose_main(void);
int driver_bson_corpus_main(void);
int driver_socket_main(bool tls);
bool driver_uri_option(mongoc_uri_t *uri, const bson_t *req, bson_t *out);
void subdoc(const bson_t *req, const char *name, bson_t *out);
void command_issue(bson_t *out, const bson_error_t *error);
void collection_concern(mongoc_collection_t *coll, const bson_t *req, bson_t *out);
void owner_preference(mongoc_collection_t *coll, mongoc_database_t *db, const bson_t *req);
bool drain_rows(mongoc_cursor_t *cursor, bson_t *output, bson_error_t *error);
bool drain(mongoc_cursor_t *cursor, bson_t *output, bson_error_t *error);
bool invoke_database_helper(mongoc_client_t *client, const bson_t *req, bson_t *output);
bool invoke_catalog(mongoc_client_t *client, mongoc_collection_t *coll, const bson_t *req,
                    const bson_t *opts, bson_t *output, bson_error_t *error, bool *ok,
                    settings_slot_t slots[2]);
void pin_overload_jitter(mongoc_client_t *client);
void invoke_bulk(mongoc_client_t *client, mongoc_client_session_t *session,
                 const bson_t *req, bson_t *output);

typedef struct {
    mongoc_bulkwrite_t *bulk;
    mongoc_bulkwriteopts_t *opts;
    mongoc_bulkwrite_insertoneopts_t *insertone;
    mongoc_bulkwrite_updateoneopts_t *updateone;
    mongoc_bulkwrite_updatemanyopts_t *updatemany;
    mongoc_bulkwrite_replaceoneopts_t *replaceone;
    mongoc_bulkwrite_deleteoneopts_t *deleteone;
    mongoc_bulkwrite_deletemanyopts_t *deletemany;
    mongoc_bulkwritereturn_t reply;
} bulk_handles_t;

bool bulk_handles_open(const bulk_handles_t *handles);
bool invoke_collection_bulk(mongoc_client_t *client, mongoc_client_session_t *session, uint32_t selected,
                            mongoc_bulk_operation_t **bulk, const bson_t *req, bson_t *out);
void invoke_bulk_handle(mongoc_client_t *client, mongoc_client_session_t *session, uint32_t selected,
                        bulk_handles_t *handles, const bson_t *req, bson_t *output);
bool invoke_session(mongoc_client_t *client, mongoc_client_session_t **session,
                    settings_slot_t slots[2], const bson_t *req, bson_t *output);
void inspect_namespace(mongoc_client_t *client, const bson_t *req, bson_t *out);
bool invoke_stream(mongoc_client_t *client, mongoc_change_stream_t **stream,
                   const bson_t *req, bson_t *output);
typedef struct {
    mongoc_cursor_t *original;
    mongoc_cursor_t *copy;
} cursor_pair_t;

bool invoke_cursor(mongoc_client_t *client, cursor_pair_t *pair, uint32_t selected,
                   const bson_t *req, bson_t *output);

#endif
