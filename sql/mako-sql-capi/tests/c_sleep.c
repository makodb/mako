#define _POSIX_C_SOURCE 200809L
#include <sqlite3.h>
#include <assert.h>
#include <limits.h>
#include <stdio.h>
#include <time.h>

static long long monotonic_ns(void) {
    struct timespec now;
    assert(clock_gettime(CLOCK_MONOTONIC, &now) == 0);
    return (long long)now.tv_sec * 1000000000LL + now.tv_nsec;
}
int main(void) {
    /* This also checks the ABI against the pinned SQLite declaration. */
    int (*sleep_ms)(int) = sqlite3_sleep;
    const int values[] = {INT_MIN, -50, -1, 0, 1, 2, 10};
    for (unsigned i = 0; i < sizeof(values) / sizeof(values[0]); i++) {
        long long start = monotonic_ns();
        int result = sleep_ms(values[i]);
        long long elapsed = monotonic_ns() - start;
        int expected = values[i] < 0 ? 0 : values[i];
        printf("{\"requested\":%d,\"returned\":%d,\"minimum_wait\":%d,\"elapsed_ns\":%lld}\n", values[i], result, elapsed >= (long long)expected * 1000000LL, elapsed);
        fflush(stdout);
    }
    return 0;
}
