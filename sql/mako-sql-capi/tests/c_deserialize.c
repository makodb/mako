#include <sqlite3.h>
#include <assert.h>
#include <stdio.h>
#include <string.h>

int main(int argc, char **argv) {
    assert(argc == 2);
    int (*load)(sqlite3 *, const char *, unsigned char *, sqlite3_int64, sqlite3_int64, unsigned int) = sqlite3_deserialize;
    unsigned char *(*save)(sqlite3 *, const char *, sqlite3_int64 *, unsigned int) = sqlite3_serialize;
    FILE *f = fopen(argv[1], "rb");
    assert(f);
    unsigned char bytes[32768];
    sqlite3_int64 size = (sqlite3_int64)fread(bytes, 1, sizeof(bytes), f);
    assert(feof(f) && size > 0);
    fclose(f);
    sqlite3 *db = NULL;
    assert(sqlite3_open(":memory:", &db) == SQLITE_OK);
    assert(load(db, "main", bytes, size, sizeof(bytes), 0) == SQLITE_OK);
    assert(sqlite3_exec(db, "UPDATE t SET x=x+1", NULL, NULL, NULL) == SQLITE_OK);
    sqlite3_int64 used = 0;
    assert(save(db, "main", &used, SQLITE_SERIALIZE_NOCOPY) == bytes && used == size);
    unsigned char *copy = save(db, "main", &used, 0);
    assert(copy && copy != bytes && used == size && memcmp(copy, bytes, (size_t)used) == 0);
    assert(load(db, "main", copy, used, used, SQLITE_DESERIALIZE_FREEONCLOSE | SQLITE_DESERIALIZE_READONLY) == SQLITE_OK);
    assert(sqlite3_exec(db, "UPDATE t SET x=42", NULL, NULL, NULL) == SQLITE_READONLY);
    sqlite3_stmt *stmt = NULL;
    assert(sqlite3_prepare_v2(db, "SELECT x FROM t", -1, &stmt, NULL) == SQLITE_OK);
    assert(sqlite3_step(stmt) == SQLITE_ROW && sqlite3_column_int(stmt, 0) == 8);
    assert(sqlite3_finalize(stmt) == SQLITE_OK);
    assert(sqlite3_close(db) == SQLITE_OK);
    puts("PASS image-round-trip");
    return 0;
}
