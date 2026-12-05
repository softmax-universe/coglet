#ifndef __APPLE__
#define _GNU_SOURCE
#endif
#include "MCPHostPlatform.h"

#include <errno.h>
#include <fcntl.h>
#include <pthread.h>
#include <stdbool.h>
#include <stdatomic.h>
#include <time.h>
#include <unistd.h>
#ifdef __APPLE__
#include <sys/event.h>
#else
#include <poll.h>
#endif

// One app control socket per helper process. Keep the owned descriptors and
// worker through Swift teardown, which can itself block.
static int control;
#ifdef __APPLE__
static int events;
#endif
static _Atomic uint64_t deadline_ns;
static atomic_bool cancelled;

static uint64_t uptime_ns(void) {
#ifdef __APPLE__
    return clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
#else
    struct timespec now;
    if (clock_gettime(CLOCK_MONOTONIC, &now) != 0) _exit(1);
    return (uint64_t)now.tv_sec * 1000000000 + now.tv_nsec;
#endif
}

static bool owner_gone(bool configuration_loaded) {
    // Level-triggered: the configuration reader may drain bytes at any time.
    // Darwin EV_EOF and Linux POLLRDHUP report closure even with queued bytes.
#ifdef __APPLE__
    struct kevent event;
    const struct timespec immediate = {0, 0};
    int count = kevent(events, NULL, 0, &event, 1, &immediate);
    return (count < 0 && errno != EINTR) || (count > 0 &&
        (configuration_loaded || (event.flags & (EV_EOF | EV_ERROR)) != 0));
#else
    struct pollfd event = { .fd = control, .events = POLLIN | POLLRDHUP };
    int count = poll(&event, 1, 0);
    return (count < 0 && errno != EINTR) || (event.revents & (POLLERR | POLLHUP | POLLNVAL | POLLRDHUP)) != 0 ||
        (configuration_loaded && (event.revents & POLLIN) != 0);
#endif
}

static void *watch_parent(void *unused) {
    (void)unused;
    const struct timespec interval = {0, 10000000};
    for (;;) {
        uint64_t deadline = atomic_load(&deadline_ns);
        if ((deadline != 0 && uptime_ns() >= deadline) || owner_gone(deadline != 0)) break;
        nanosleep(&interval, NULL);
    }
    uint64_t stop_by = uptime_ns() + 250000000;
    atomic_store(&cancelled, true);
    while (uptime_ns() < stop_by) nanosleep(&interval, NULL);
    // Main may be inside Security.framework, libproc or cleanup. Avoid Swift
    // defers, stdio and atexit handlers on the forced path.
    _exit(1);
}

int mcp_parent_watchdog_start(int descriptor) {
    control = fcntl(descriptor, F_DUPFD_CLOEXEC, 3);
    if (control < 0) return -1;
#ifdef __APPLE__
    events = kqueue();
    struct kevent event;
    EV_SET(&event, control, EVFILT_READ, EV_ADD, 0, 0, NULL);
    if (events < 0 || fcntl(events, F_SETFD, FD_CLOEXEC) < 0 ||
        kevent(events, &event, 1, NULL, 0, NULL) < 0) {
        if (events >= 0) close(events);
        close(control);
        return -1;
    }
#endif
    pthread_t worker;
    if (pthread_create(&worker, NULL, watch_parent, NULL) == 0) return 0;
#ifdef __APPLE__
    close(events);
#endif
    close(control);
    return -1;
}

void mcp_parent_watchdog_arm(uint64_t deadline) {
    atomic_store(&deadline_ns, deadline);
}

int mcp_parent_watchdog_cancelled(void) {
    return atomic_load(&cancelled);
}
