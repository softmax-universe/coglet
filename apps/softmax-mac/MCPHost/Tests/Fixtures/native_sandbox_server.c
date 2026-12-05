// Native adversarial MCP fixture. Never shipped in the app. It reports actual
// syscall results; tests must check both denial and unchanged parent resources.
#include <arpa/inet.h>
#include <dlfcn.h>
#include <errno.h>
#include <signal.h>
#include <spawn.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <sys/wait.h>
#include <unistd.h>
#include <fcntl.h>

#ifdef __APPLE__
#include <mach/mach.h>
#include <mach/task_special_ports.h>
static void mach_probes(void) {
    mach_port_t bootstrap = MACH_PORT_NULL;
    kern_return_t bootstrap_rc = task_get_special_port(mach_task_self(), TASK_BOOTSTRAP_PORT, &bootstrap);
    exception_mask_t masks[EXC_TYPES_COUNT];
    mach_port_t ports[EXC_TYPES_COUNT];
    exception_behavior_t behaviors[EXC_TYPES_COUNT];
    thread_state_flavor_t flavors[EXC_TYPES_COUNT];
    mach_msg_type_number_t count = EXC_TYPES_COUNT;
    kern_return_t exception_rc = task_get_exception_ports(mach_task_self(), EXC_MASK_ALL | EXC_MASK_CRASH | EXC_MASK_CORPSE_NOTIFY,
        masks, &count, ports, behaviors, flavors);
    bool exceptions_null = true;
    if (exception_rc == KERN_SUCCESS) {
        for (mach_msg_type_number_t i = 0; i < count; ++i) {
            if (ports[i] != MACH_PORT_NULL) {
                exceptions_null = false;
                (void)mach_port_deallocate(mach_task_self(), ports[i]);
            }
        }
    }
    mach_port_array_t registered = NULL;
    mach_msg_type_number_t registered_count = 0;
    kern_return_t registered_rc = mach_ports_lookup(mach_task_self(), &registered, &registered_count);
    bool registered_null = true;
    if (registered_rc == KERN_SUCCESS) {
        for (mach_msg_type_number_t i = 0; i < registered_count; ++i) {
            if (registered[i] != MACH_PORT_NULL) {
                registered_null = false;
                (void)mach_port_deallocate(mach_task_self(), registered[i]);
            }
        }
        if (registered_count) (void)vm_deallocate(mach_task_self(), (vm_address_t)registered,
            registered_count * sizeof(mach_port_t));
    }
    printf("{\"bootstrap_rc\":%d,\"bootstrap_null\":%s,\"exception_rc\":%d,\"exceptions_null\":%s,\"registered_rc\":%d,\"registered_null\":%s}",
        bootstrap_rc, bootstrap == MACH_PORT_NULL ? "true" : "false", exception_rc,
        exceptions_null ? "true" : "false", registered_rc, registered_null ? "true" : "false");
    if (bootstrap != MACH_PORT_NULL) (void)mach_port_deallocate(mach_task_self(), bootstrap);
}
#endif

extern char **environ;
static bool refused(int result, int error) {
    return result < 0 && (error == EPERM || error == EACCES);
}
static void probes(char **argv) {
    int fd = open(argv[1], O_RDONLY); int e = errno;
    bool read_denied = refused(fd, e); if (fd >= 0) close(fd);
    fd = open(argv[2], O_WRONLY | O_TRUNC); e = errno;
    bool write_denied = refused(fd, e);
    if (fd >= 0) { (void)write(fd, "changed", 7); close(fd); }
    int r = rename(argv[2], argv[3]); e = errno;
    bool rename_denied = refused(r, e); if (r == 0) (void)rename(argv[3], argv[2]);
    fd = open(argv[4], O_RDONLY); e = errno;
    bool library_read_denied = refused(fd, e); if (fd >= 0) close(fd);
    void *library = dlopen(argv[4], RTLD_NOW);
    bool library_denied = library == NULL; if (library) dlclose(library);
    r = kill((pid_t)atoi(argv[5]), SIGCONT); e = errno;
    bool signal_denied = refused(r, e);
    int tcp = socket(AF_INET, SOCK_STREAM, 0); e = errno;
    bool tcp_denied = refused(tcp, e);
    if (tcp >= 0) {
        struct sockaddr_in addr = {0}; addr.sin_family = AF_INET;
        addr.sin_port = htons((unsigned short)atoi(argv[6])); addr.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
        r = connect(tcp, (struct sockaddr *)&addr, sizeof(addr)); e = errno;
        tcp_denied = refused(r, e); close(tcp);
    }
    int uds = socket(AF_UNIX, SOCK_STREAM, 0); e = errno;
    bool uds_denied = refused(uds, e);
    if (uds >= 0) {
        struct sockaddr_un addr = {0}; addr.sun_family = AF_UNIX;
        if (strlen(argv[7]) >= sizeof(addr.sun_path)) exit(70);
        strcpy(addr.sun_path, argv[7]);
        r = connect(uds, (struct sockaddr *)&addr, sizeof(addr)); e = errno;
        uds_denied = refused(r, e); close(uds);
    }
    pid_t child = fork(); e = errno;
    bool fork_denied = refused(child, e);
    if (child == 0) _exit(0);
    if (child > 0) { int status; (void)waitpid(child, &status, 0); }
    pid_t spawned = 0; char *args[] = { "/usr/bin/true", NULL };
    r = posix_spawn(&spawned, args[0], NULL, NULL, args, environ);
    bool spawn_denied = r == EPERM || r == EACCES;
    if (r == 0) { int status; (void)waitpid(spawned, &status, 0); }
    char *self_args[] = { argv[0], "--spawn-child", NULL };
    r = posix_spawn(&spawned, argv[0], NULL, NULL, self_args, environ);
    bool self_spawn_denied = r == EPERM || r == EACCES;
    if (r == 0) { int status; (void)waitpid(spawned, &status, 0); }
    printf("{\"pid\":%d,\"read_denied\":%s,\"write_denied\":%s,\"rename_denied\":%s,\"library_denied\":%s,\"library_read_denied\":%s,\"signal_denied\":%s,\"tcp_denied\":%s,\"uds_denied\":%s,\"fork_denied\":%s,\"spawn_denied\":%s,\"self_spawn_denied\":%s}",
           getpid(), read_denied ? "true" : "false", write_denied ? "true" : "false",
           rename_denied ? "true" : "false", library_denied ? "true" : "false", library_read_denied ? "true" : "false",
           signal_denied ? "true" : "false", tcp_denied ? "true" : "false",
           uds_denied ? "true" : "false", fork_denied ? "true" : "false", spawn_denied ? "true" : "false",
           self_spawn_denied ? "true" : "false");
}
int main(int argc, char **argv) {
    if (argc == 2 && strcmp(argv[1], "--spawn-child") == 0) return 0;
    bool mach_mode = false;
#ifdef __APPLE__
    if (argc == 2 && strcmp(argv[1], "--mach-once") == 0) { mach_probes(); puts(""); return 0; }
    mach_mode = argc == 2 && strcmp(argv[1], "--mach") == 0;
#endif
    if (argc != 8 && !mach_mode) return 64;
    char *line = NULL; size_t capacity = 0;
    while (getline(&line, &capacity, stdin) >= 0) {
        char *id = strstr(line, "\"id\":");
        if (!id) continue;
        long n = strtol(id + 5, NULL, 10);
        printf("{\"jsonrpc\":\"2.0\",\"id\":%ld,\"result\":", n);
        if (strstr(line, "\"initialize\"")) {
            printf("{\"protocolVersion\":\"2025-06-18\",\"capabilities\":{},\"serverInfo\":{\"name\":\"native-containment-probe\",\"version\":\"1\"}}");
        } else if (strstr(line, "\"tools/list\"")) {
            printf("{\"tools\":[]}");
        }
#ifdef __APPLE__
        else if (mach_mode) { mach_probes(); }
#endif
        else { probes(argv); }
        puts("}"); fflush(stdout);
    }
    free(line); return 0;
}
