#ifndef MAKO_CONTRACT_DRIVER_H
#define MAKO_CONTRACT_DRIVER_H

#include <mongoc/mongoc.h>

const char *text(const bson_t *req, const char *name);
void subdoc(const bson_t *req, const char *name, bson_t *out);
bool drain(mongoc_cursor_t *cursor, bson_t *output, bson_error_t *error);
bool invoke_catalog(mongoc_client_t *client, mongoc_collection_t *coll, const bson_t *req,
                    const bson_t *opts, bson_t *output, bson_error_t *error, bool *ok);
void invoke_bulk(mongoc_client_t *client, mongoc_client_session_t *session,
                 const bson_t *req, bson_t *output);
bool invoke_session(mongoc_client_t *client, mongoc_client_session_t **session,
                    const bson_t *req, bson_t *output);
bool invoke_stream(mongoc_client_t *client, mongoc_change_stream_t **stream,
                   const bson_t *req, bson_t *output);
bool invoke_cursor(mongoc_client_t *client, mongoc_cursor_t **cursor,
                   const bson_t *req, bson_t *output);

#endif
