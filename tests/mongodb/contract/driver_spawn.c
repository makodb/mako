/* The external analysis process in these tests is another copy of this
 * observer. Only fixed options are passed, using a private directory, a
 * link back to this executable and an inherited receipt pipe. */
#include "driver.h"
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

static int receipt(void) {
    const char *value = getenv("SPEC_ANALYSIS_PIPE");
    char *end = NULL;
    if (!value || !*value) exit(2);
    long fd = strtol(value, &end, 10);
    struct stat pipe_stat;
    if (*end || fd < 3 || fd > 65535 || fstat((int)fd, &pipe_stat) || !S_ISFIFO(pipe_stat.st_mode)) exit(2);
    return (int)fd;
}

int observed_child(int argc, char **argv) {
    if (argc < 1 || argc > 6) return 2;
    struct stat sink;
    if (stat("/dev/null", &sink)) return 2;
    bool redirected = true;
    for (int fd = 1; fd <= 2; ++fd) {
        struct stat stream;
        if (fstat(fd, &stream) || !S_ISCHR(stream.st_mode) || stream.st_rdev != sink.st_rdev) redirected = false;
    }
    bson_t doc = BSON_INITIALIZER;
    bson_array_builder_t *args;
    BSON_APPEND_ARRAY_BUILDER_BEGIN(&doc, "args", &args);
    for (int i = 1; i < argc; ++i) {
        bson_array_builder_append_utf8(args, argv[i], -1);
    }
    bson_append_array_builder_end(&doc, args);
    BSON_APPEND_BOOL(&doc, "redirected", redirected);
    bool sent = doc.len < 512 && write(receipt(), bson_get_data(&doc), doc.len) == (ssize_t)doc.len;
    bson_destroy(&doc);
    return sent ? 0 : 2;
}

void observe_spawn_options(mongoc_auto_encryption_opts_t *opts, const char *mode, bson_t *extra) {
    struct stat here, own, target;
    if (stat(".", &here) || here.st_uid != geteuid() || (here.st_mode & 077) ||
        stat("/proc/self/exe", &own) || stat("./mongocryptd", &target) ||
        own.st_dev != target.st_dev || own.st_ino != target.st_ino) exit(2);
    (void)receipt();
    BSON_APPEND_UTF8(extra, "mongocryptdSpawnPath", "./");
    if (!strcmp(mode, "bypass") || !strcmp(mode, "bypass-down")) {
        BSON_APPEND_BOOL(extra, "mongocryptdBypassSpawn", true);
    } else if (!strcmp(mode, "shared-required")) {
        BSON_APPEND_BOOL(extra, "cryptSharedLibRequired", true);
    } else if (!strcmp(mode, "bypass-auto")) {
        mongoc_auto_encryption_opts_set_bypass_auto_encryption(opts, true);
    } else if (!strcmp(mode, "bypass-analysis")) {
        mongoc_auto_encryption_opts_set_bypass_query_analysis(opts, true);
    } else if (!strcmp(mode, "append") || !strcmp(mode, "equals") ||
               !strcmp(mode, "separate") || !strcmp(mode, "integer")) {
        bson_array_builder_t *args;
        BSON_APPEND_ARRAY_BUILDER_BEGIN(extra, "mongocryptdSpawnArgs", &args);
        bson_array_builder_append_utf8(args, "--quiet", -1);
        if (!strcmp(mode, "equals")) {
            bson_array_builder_append_utf8(args, "--idleShutdownTimeoutSecs=17", -1);
        } else if (strcmp(mode, "append")) {
            bson_array_builder_append_utf8(args, "--idleShutdownTimeoutSecs", -1);
            if (!strcmp(mode, "integer")) bson_array_builder_append_int32(args, 17);
            else bson_array_builder_append_utf8(args, "17", -1);
        }
        bson_append_array_builder_end(extra, args);
    } else if (strcmp(mode, "default") && strcmp(mode, "retry") && strcmp(mode, "down")) {
        exit(2);
    }
}
