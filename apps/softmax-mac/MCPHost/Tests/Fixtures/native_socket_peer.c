#include "MCPHostPlatform.h"

#include <stdio.h>
#include <stdlib.h>
#include <sys/socket.h>
#include <unistd.h>

#ifdef __APPLE__
#include <sys/wait.h>
#endif

static void require(int condition, const char *message) {
    if (!condition) {
        fprintf(stderr, "%s\n", message);
        exit(1);
    }
}

int main(void) {
    alarm(10);
    int sockets[2];
    require(socketpair(AF_UNIX, SOCK_STREAM, 0, sockets) == 0, "socketpair");
    require(mcp_peer_owns_socket(-1, getpid()) == 0, "negative descriptor");
    require(mcp_peer_owns_socket(sockets[0], -1) == 0, "negative PID");
#ifdef __APPLE__
    require(mcp_peer_owns_socket(sockets[0], getpid()) == 1, "connected reciprocal socket");
    require(close(sockets[1]) == 0, "close peer");
    require(mcp_peer_owns_socket(sockets[0], getpid()) == 0, "closed peer");
    require(mcp_peer_owns_socket(sockets[1], getpid()) == 0, "closed descriptor");
    require(close(sockets[0]) == 0, "close local endpoint");

    require(socketpair(AF_UNIX, SOCK_STREAM, 0, sockets) == 0, "retained socketpair");
    require(mcp_peer_owns_socket(sockets[0], getpid()) == 1, "original owner");
    pid_t holder = fork();
    require(holder >= 0, "fork");
    char byte = 'R';
    if (holder == 0) {
        // Keep only the peer endpoint and signal actual possession over it.
        if (close(sockets[0]) != 0 || write(sockets[1], &byte, 1) != 1) {
            _exit(1);
        }
        _exit(read(sockets[1], &byte, 1) == 0 ? 0 : 1);
    }
    require(close(sockets[1]) == 0, "original owner relinquishes peer endpoint");
    require(read(sockets[0], &byte, 1) == 1 && byte == 'R', "holder is ready");
    require(mcp_peer_owns_socket(sockets[0], holder) == 1, "actual cross-process holder");
    require(mcp_peer_owns_socket(sockets[0], getpid()) == 0, "original owner is now the wrong PID");
    require(close(sockets[0]) == 0, "release holder");
    int status;
    require(waitpid(holder, &status, 0) == holder && WIFEXITED(status)
            && WEXITSTATUS(status) == 0, "holder exited cleanly");
#else
    require(mcp_peer_owns_socket(sockets[0], getpid()) == 0,
            "non-macOS must deny ownership even for a connected peer");
    close(sockets[0]);
    close(sockets[1]);
#endif
    return 0;
}
