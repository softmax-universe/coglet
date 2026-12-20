#include "MCPHostPlatform.h"

#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

static uint64_t uptime_ns(void) {
#ifdef __APPLE__
    return clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
#else
    struct timespec now;
    if (clock_gettime(CLOCK_MONOTONIC, &now) != 0) _exit(2);
    return (uint64_t)now.tv_sec * 1000000000 + now.tv_nsec;
#endif
}

int main(int argc, char **argv) {
    if (argc != 2 || mcp_parent_watchdog_start(STDIN_FILENO) != 0) return 2;
    if (write(STDOUT_FILENO, "S", 1) != 1) return 2;
    if (strcmp(argv[1], "startup") != 0) {
        // Leave the launch byte queued during simulated startup auth.
        const struct timespec delay = {0, 400000000};
        nanosleep(&delay, NULL);
        char frame;
        if (mcp_parent_watchdog_cancelled() ||
            read(STDIN_FILENO, &frame, 1) != 1 || frame != 'F') return 2;
        mcp_parent_watchdog_arm(uptime_ns() +
            (strcmp(argv[1], "expiry") == 0 ? 300000000 : 10000000000));
        if (write(STDOUT_FILENO, "A", 1) != 1) return 2;
    }
    // Simulate a synchronous auth call with no cooperative cancellation.
    for (;;) pause();
}
