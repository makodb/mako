#ifndef MAKO_CONTRACT_DRIVER_H
#define MAKO_CONTRACT_DRIVER_H

#include <mongoc/mongoc.h>

const char *text(const bson_t *req, const char *name);
void subdoc(const bson_t *req, const char *name, bson_t *out);
void invoke_bulk(mongoc_client_t *client, const bson_t *req, bson_t *output);

#endif
