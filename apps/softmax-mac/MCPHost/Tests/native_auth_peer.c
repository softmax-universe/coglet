/* Native signed socket peer: the connecting process itself carries the tested
 * code signature. No interpreter, exec-after-connect, credential logging or
 * production authentication bypass. stdout contains only the first wire frame.
 */
#define _POSIX_C_SOURCE 200809L
#include <sys/socket.h>
#include <sys/un.h>
#include <sys/time.h>
#include <sys/wait.h>
#include <unistd.h>
#include <errno.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <signal.h>
#include <time.h>

static int read_exact(int fd, unsigned char *p, size_t n) {
    size_t done = 0;
    while (done < n) {
        ssize_t got = read(fd, p + done, n - done);
        if (got < 0 && errno == EINTR) continue;
        if (got == 0 || (got < 0 && (errno == ECONNRESET || errno == EPIPE)))
            return done == 0 ? 0 : -1;
        if (got < 0) return -1;
        done += (size_t)got;
    }
    return 1;
}
static int connect_ready(const struct sockaddr_un *address) {
    struct timespec start, now;
    if (clock_gettime(CLOCK_MONOTONIC, &start) != 0) return -1;
    for (;;) {
        if (clock_gettime(CLOCK_MONOTONIC, &now) != 0 ||
            (now.tv_sec - start.tv_sec) * 1000000000LL + now.tv_nsec - start.tv_nsec >= 2000000000LL)
            return -1;
        int fd = socket(AF_UNIX, SOCK_STREAM, 0);
        if (fd < 0) return -1;
        struct timeval timeout = {.tv_sec = 3, .tv_usec = 0};
        if (setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &timeout, sizeof(timeout)) != 0 ||
            setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, &timeout, sizeof(timeout)) != 0) {
            close(fd); return -1;
        }
        if (connect(fd, (const struct sockaddr *)address, sizeof(*address)) == 0) return fd;
        int error = errno;
        close(fd);
        if (error != ENOENT && error != ECONNREFUSED && error != EINTR) return -1;
#ifdef MCP_AUTH_PEER_TEST_HOOKS
        /* Fixture-only synchronization. Real signed peers compile without this. */
        if (error == ECONNREFUSED && getenv("MCP_AUTH_TEST_RETRY_SIGNAL")) {
            fputs("connect-refused\n", stderr);
            fflush(stderr);
        }
#endif
        struct timespec pause = {.tv_sec = 0, .tv_nsec = 10000000};
        nanosleep(&pause, NULL);
    }
}

int main(int argc, char **argv) {
    if (argc != 4) return 2;
    signal(SIGPIPE, SIG_IGN);
    unsigned char token[32];
    FILE *file = fopen(argv[2], "rb");
    if (!file) return 2;
    int valid = fread(token, 1, sizeof(token), file) == sizeof(token) && fgetc(file) == EOF;
    fclose(file);
    if (!valid) return 2;
    size_t count = sizeof(token);
    if (!strcmp(argv[3], "wrong")) token[0] ^= 0xff;
    else if (!strcmp(argv[3], "partial")) count = sizeof(token) - 1;
    else if (!strcmp(argv[3], "missing")) count = 0;
    else if (strcmp(argv[3], "correct") && strcmp(argv[3], "retained")) return 2;
    struct sockaddr_un address = {0};
    address.sun_family = AF_UNIX;
    if (strlen(argv[1]) >= sizeof(address.sun_path)) return 2;
    memcpy(address.sun_path, argv[1], strlen(argv[1]) + 1);
    /* Retry only startup connection races, before sending any bearer bytes. */
    int fd = connect_ready(&address);
    if (fd < 0) return 2;
    if (!strcmp(argv[3], "retained")) {
        /* Regression control: the signed origin stays alive, but relinquishes
         * its endpoint. The child cannot send until close has completed. This
         * is actual descriptor possession, not simulated PID reuse. */
        int sync[2];
        if (pipe(sync) != 0) { close(fd); return 5; }
        pid_t child = fork();
        if (child < 0) { close(sync[0]); close(sync[1]); close(fd); return 5; }
        if (child > 0) {
            close(fd);
            close(sync[0]);
            ssize_t sent;
            do { sent = write(sync[1], "R", 1); } while (sent < 0 && errno == EINTR);
            close(sync[1]);
            if (sent != 1) kill(child, SIGKILL);
            int status = 0;
            pid_t waited;
            do { waited = waitpid(child, &status, 0); } while (waited < 0 && errno == EINTR);
            return sent == 1 && waited == child && WIFEXITED(status) ? WEXITSTATUS(status) : 5;
        }
        alarm(4); /* Bounded even if the parent or fixture driver disappears. */
        close(sync[1]);
        unsigned char ready = 0;
        int synchronized = read_exact(sync[0], &ready, 1);
        close(sync[0]);
        if (synchronized != 1 || ready != 'R') { close(fd); return 5; }
        struct timespec pause = {.tv_sec = 0, .tv_nsec = 200000000};
        while (nanosleep(&pause, &pause) < 0 && errno == EINTR) {}
    }
    size_t sent = 0;
    while (sent < count) {
        ssize_t n = write(fd, token + sent, count - sent);
        if (n < 0 && errno == EINTR) continue;
        if (n < 0 && (errno == EPIPE || errno == ECONNRESET)) break;
        if (n <= 0) { close(fd); return 2; }
        sent += (size_t)n;
    }
    memset(token, 0, sizeof(token));
    unsigned char prefix[4];
    int got = read_exact(fd, prefix, sizeof(prefix));
    if (got == 0) { close(fd); return 0; } /* authenticated refusal/EOF */
    if (got < 0) { close(fd); return 3; } /* timeout or partial frame is NOT refusal */
    uint32_t length = ((uint32_t)prefix[0] << 24) | ((uint32_t)prefix[1] << 16) |
                      ((uint32_t)prefix[2] << 8) | prefix[3];
    if (!length || length > 1048576) { close(fd); return 4; }
    unsigned char *body = malloc(length);
    if (!body || read_exact(fd, body, length) != 1) { free(body); close(fd); return 4; }
    close(fd);
    if (fwrite(prefix, 1, sizeof(prefix), stdout) != sizeof(prefix) ||
        fwrite(body, 1, length, stdout) != length) { free(body); return 4; }
    free(body);
    return 0;
}
