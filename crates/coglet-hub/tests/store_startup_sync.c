// Test-only preload; never linked into production. Count/delay/fail real syncs
// only while the child-owned measurement file exists (Store::open, not Drop).
#define _GNU_SOURCE
#include <dlfcn.h>
#include <errno.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <time.h>
#include <unistd.h>

static atomic_uint calls;
static int measured_sync(int fd, const char *symbol) {
    int (*real_sync)(int) = dlsym(RTLD_NEXT, symbol);
    if (!real_sync) { errno = EIO; return -1; }
    const char *active = getenv("COGLET_STORE_SYNC_ACTIVE");
    if (active && access(active, F_OK) == 0) {
        unsigned call = atomic_fetch_add(&calls, 1) + 1;
        char link[64], path[4096];
        snprintf(link, sizeof(link), "/proc/self/fd/%d", fd);
        ssize_t size = readlink(link, path, sizeof(path) - 1);
        if (size < 0) size = 0;
        path[size] = '\0';
        fprintf(stderr, "STORE_OPEN_SYNC %u %s\n", call, path);
        // Fixed per-sync latency exposes amplification independently of disk speed.
        const char *delay_ms = getenv("COGLET_STORE_SYNC_DELAY_MS");
        unsigned long ms = delay_ms ? strtoul(delay_ms, NULL, 10) : 10;
        struct timespec delay = { .tv_sec = ms / 1000, .tv_nsec = (ms % 1000) * 1000000 };
        while (nanosleep(&delay, &delay) == -1 && errno == EINTR) {}
        const char *fail = getenv("COGLET_STORE_SYNC_FAIL");
        // A persistent storage fault, including SQLite's internal retries.
        if (fail && call >= strtoul(fail, NULL, 10)) {
            errno = EIO;
            return -1;
        }
    }
    return real_sync(fd);
}
int fsync(int fd) { return measured_sync(fd, "fsync"); }
int fdatasync(int fd) { return measured_sync(fd, "fdatasync"); }
