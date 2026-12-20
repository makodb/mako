#ifndef MAKO_CONTRACT_DRIVER_H
#define MAKO_CONTRACT_DRIVER_H

#include <mongoc/mongoc.h>

const char *text(const bson_t *req, const char *name);
void subdoc(const bson_t *req, const char *name, bson_t *out);
void invoke_bulk(mongoc_client_t *client, mongoc_client_session_t *session,
                 const bson_t *req, bson_t *output);
bool invoke_session(mongoc_client_t *client, mongoc_client_session_t **session,
                    const bson_t *req, bson_t *output);
bool invoke_stream(mongoc_client_t *client, mongoc_change_stream_t **stream,
                   const bson_t *req, bson_t *output);
bool invoke_cursor(mongoc_client_t *client, mongoc_cursor_t **cursor,
                   const bson_t *req, bson_t *output);

#endif
