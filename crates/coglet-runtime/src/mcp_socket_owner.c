// Darwin LOCAL_PEERTOKEN alone can resolve a stale listener PID after reuse.
// Require the authenticated process to hold the exact accepted peer socket.
// This is a second, fail-closed binding, not a replacement for code validation.
#include <libproc.h>
#include <sys/proc_info.h>
#include <sys/socket.h>
#include <unistd.h>
#include <stdlib.h>
#include <string.h>

int coglet_mcp_peer_owns_socket(int fd, int peer_pid) {
    struct socket_fdinfo local;
    memset(&local, 0, sizeof(local));
    if (proc_pidfdinfo(getpid(), fd, PROC_PIDFDSOCKETINFO, &local, sizeof(local)) != sizeof(local)
        || local.psi.soi_kind != SOCKINFO_UN
        || local.psi.soi_family != AF_UNIX
        || local.psi.soi_so == 0
        || local.psi.soi_proto.pri_un.unsi_conn_so == 0) return 0;
    int size = proc_pidinfo(peer_pid, PROC_PIDLISTFDS, 0, NULL, 0);
    if (size <= 0 || size > 4096 * (int)sizeof(struct proc_fdinfo)) return 0;
    // Extra capacity detects a growing table rather than silently truncating it.
    size += 32 * sizeof(struct proc_fdinfo);
    struct proc_fdinfo *fds = calloc(1, size);
    if (fds == NULL) return 0;
    int used = proc_pidinfo(peer_pid, PROC_PIDLISTFDS, 0, fds, size);
    int matched = 0;
    if (used > 0 && used < size && used % sizeof(*fds) == 0) {
        for (int i = 0; i < used / (int)sizeof(*fds); i++) {
            if (fds[i].proc_fdtype != PROX_FDTYPE_SOCKET) continue;
            struct socket_fdinfo peer;
            memset(&peer, 0, sizeof(peer));
            if (proc_pidfdinfo(peer_pid, fds[i].proc_fd, PROC_PIDFDSOCKETINFO, &peer, sizeof(peer)) != sizeof(peer)) continue;
            if (peer.psi.soi_kind == SOCKINFO_UN && peer.psi.soi_family == AF_UNIX
                && peer.psi.soi_so == local.psi.soi_proto.pri_un.unsi_conn_so
                && peer.psi.soi_proto.pri_un.unsi_conn_so == local.psi.soi_so) {
                matched = 1;
                break;
            }
        }
    }
    free(fds);
    return matched;
}
