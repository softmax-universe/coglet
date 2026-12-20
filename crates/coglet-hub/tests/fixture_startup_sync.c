// Test-only preload: delay exactly the first real SQLite sync in this process.
#define _GNU_SOURCE
#include <dlfcn.h>
#include <errno.h>
#include <stdatomic.h>
#include <stdio.h>
#include <time.h>
#include <unistd.h>

static atomic_flag delayed = ATOMIC_FLAG_INIT;

static void first_sync(int fd) {
    if (!atomic_flag_test_and_set(&delayed)) {
        char link[64], path[4096];
        snprintf(link, sizeof(link), "/proc/self/fd/%d", fd);
        ssize_t size = readlink(link, path, sizeof(path) - 1);
        if (size < 0) size = 0;
        path[size] = '\0';
        fprintf(stderr, "COGLET_STARTUP_SYNC_STALL begin %s\n", path);
        struct timespec delay = { .tv_sec = 2, .tv_nsec = 300000000 };
        while (nanosleep(&delay, &delay) == -1 && errno == EINTR) {}
        fprintf(stderr, "COGLET_STARTUP_SYNC_STALL end\n");
    }
}

int fsync(int fd) {
    int (*real_sync)(int) = dlsym(RTLD_NEXT, "fsync");
    if (!real_sync) { errno = EIO; return -1; }
    first_sync(fd);
    return real_sync(fd);
}

int fdatasync(int fd) {
    int (*real_sync)(int) = dlsym(RTLD_NEXT, "fdatasync");
    if (!real_sync) { errno = EIO; return -1; }
    first_sync(fd);
    return real_sync(fd);
}
