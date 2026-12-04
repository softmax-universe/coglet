// Install only at single-threaded executable bootstrap, before any launch-capable
// runtime is started. A policy installed after concurrent fork/exec begins cannot
// retroactively fence a syscall that already passed its MAC policy check.
#include <libproc.h>
#include <pthread.h>
#include <stdint.h>
#if __has_include(<sandbox.h>)
#include <sandbox.h>
#else
// Zig's Darwin cross-check headers omit sandbox.h. These are the public Apple
// SDK declarations, not replacement implementations: native builds include the
// SDK header above and still link/execute the real Seatbelt functions. Keep the
// full runtime in apple-check rather than excluding it for this missing header.
extern int sandbox_init(const char *profile, uint64_t flags, char **errorbuf);
extern void sandbox_free_error(char *errorbuf);
#endif
#include <sys/proc_info.h>
#include <unistd.h>
#include <string.h>

int coglet_mcp_install_process_custody(void) {
    struct proc_taskinfo task;
    memset(&task, 0, sizeof(task));
    if (pthread_main_np() != 1
        || proc_pidinfo(getpid(), PROC_PIDTASKINFO, 0, &task, sizeof(task)) != sizeof(task)
        || task.pti_threadnum != 1) return 0;

    // This is lifetime-wide inheritance custody, NOT a general sandbox. Deny
    // exec too: replacing this image in the socket-to-CLOEXEC interval would
    // otherwise inherit its descriptor without creating a child process.
    char *error = NULL;
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
    int result = sandbox_init("(version 1)(allow default)(deny process-fork)(deny process-exec)", 0, &error);
    if (error != NULL) sandbox_free_error(error);
#pragma clang diagnostic pop
    return result == 0;
}
