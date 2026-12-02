#define main single_connection_oracle_main
#include "sql_differential.c"
#undef main
#include <sys/stat.h>

int main(int argc, char **argv) {
    assert(argc == 2);
    assert(sqlite3_libversion_number() == 3050004);
    sqlite3 *db[3] = {0};
    for (int i = 0; i < 3; i++) {
        int flags = i == 2 ? SQLITE_OPEN_READONLY : SQLITE_OPEN_READWRITE | SQLITE_OPEN_CREATE;
        assert(sqlite3_open_v2(argv[1], &db[i], flags, NULL) == SQLITE_OK);
    }
    printf("{\"version\":\"%s\",\"source_id\":\"%s\"}\n", sqlite3_libversion(), sqlite3_sourceid());
    char header[64];
    while (fgets(header, sizeof(header), stdin)) {
        int which = header[0] == 'a' ? 0 : header[0] == 'b' ? 1 : 2;
        assert(header[1] == ' ');
        char *end = NULL;
        unsigned long length = strtoul(header + 2, &end, 10);
        assert(end && *end == '\n' && end[1] == 0 && length > 0 && length < 100000);
        char *sql = malloc(length + 1);
        assert(sql && fread(sql, 1, length, stdin) == length);
        sql[length] = 0;
        if (strcmp(sql, "$reopen") == 0) {
            assert(sqlite3_close(db[which]) == SQLITE_OK);
            int flags = which == 2 ? SQLITE_OPEN_READONLY : SQLITE_OPEN_READWRITE | SQLITE_OPEN_CREATE;
            assert(sqlite3_open_v2(argv[1], &db[which], flags, NULL) == SQLITE_OK);
            printf("{\"reopened\":true}\n");
        } else {
            execute(db[which], sql, (int)length);
        }
        struct stat file;
        assert(stat(argv[1], &file) == 0);
        printf("{\"bytes\":%jd,\"autocommit\":[%d,%d,%d]}\n", (intmax_t)file.st_size,
               sqlite3_get_autocommit(db[0]), sqlite3_get_autocommit(db[1]), sqlite3_get_autocommit(db[2]));
        fflush(stdout);
        free(sql);
    }
    assert(!ferror(stdin));
    for (int i = 0; i < 3; i++) assert(sqlite3_close(db[i]) == SQLITE_OK);
    return 0;
}
