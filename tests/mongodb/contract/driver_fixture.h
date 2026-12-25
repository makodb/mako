/* Small, checked readers shared by the in-process driver fixtures. */
#ifndef MAKO_CONTRACT_DRIVER_FIXTURE_H
#define MAKO_CONTRACT_DRIVER_FIXTURE_H

#include "driver.h"
#include <stdlib.h>

static int64_t number(const bson_t *doc, const char *key) {
    bson_iter_t it;
    if (!bson_iter_init_find(&it, doc, key) || !BSON_ITER_HOLDS_INT(&it)) exit(2);
    return bson_iter_as_int64(&it);
}

static bson_iter_t elements(const bson_t *doc, const char *key) {
    bson_iter_t array, items;
    if (!bson_iter_init_find(&array, doc, key) || !BSON_ITER_HOLDS_ARRAY(&array) ||
        !bson_iter_recurse(&array, &items)) exit(2);
    return items;
}

static void view(bson_iter_t *it, bson_t *doc) {
    const uint8_t *data;
    uint32_t length;
    if (!BSON_ITER_HOLDS_DOCUMENT(it)) exit(2);
    bson_iter_document(it, &length, &data);
    if (!bson_init_static(doc, data, length)) exit(2);
}

#endif
