#include "MCPHostPlatform.h"

#ifdef __APPLE__
#include <libproc.h>
#include <sys/proc_info.h>
#include <sys/socket.h>
#include <unistd.h>

static int read_socket(int pid, int fd, struct socket_info *socket) {
    struct socket_fdinfo info = {0};
    if (proc_pidfdinfo(pid, fd, PROC_PIDFDSOCKETINFO, &info, sizeof(info))
        != (int)sizeof(info)) {
        return 0;
    }
    *socket = info.psi;
    return 1;
}

static int is_unix_stream(const struct socket_info *socket) {
    return socket->soi_kind == SOCKINFO_UN && socket->soi_family == AF_UNIX
        && socket->soi_type == SOCK_STREAM;
}

int mcp_peer_owns_socket(int descriptor, int peer_pid) {
    struct socket_info local;
    if (descriptor < 0 || peer_pid <= 0 || !read_socket(getpid(), descriptor, &local)
        || !is_unix_stream(&local) || local.soi_so == 0
        || local.soi_proto.pri_un.unsi_conn_so == 0) {
        return 0;
    }

    // Reserve one extra entry so a full or truncated list fails closed.
    struct proc_fdinfo entries[4096 + 1];
    const int capacity = (int)sizeof(entries);
    const int entry_size = (int)sizeof(entries[0]);
    const int used = proc_pidinfo(peer_pid, PROC_PIDLISTFDS, 0, entries, capacity);
    if (used <= 0 || used >= capacity || used % entry_size != 0) {
        return 0;
    }

    int found = 0;
    for (int i = 0; i < used / entry_size; ++i) {
        if (entries[i].proc_fd < 0) {
            return 0;
        }
        if (entries[i].proc_fdtype != PROX_FDTYPE_SOCKET) {
            continue;
        }
        struct socket_info peer;
        if (!read_socket(peer_pid, entries[i].proc_fd, &peer)) {
            return 0;
        }
        if (is_unix_stream(&peer)
            && peer.soi_so == local.soi_proto.pri_un.unsi_conn_so
            && peer.soi_proto.pri_un.unsi_conn_so == local.soi_so) {
            found = 1;
        }
    }
    return found;
}
#else
int mcp_peer_owns_socket(int descriptor, int peer_pid) {
    (void)descriptor;
    (void)peer_pid;
    return 0;
}
#endif
