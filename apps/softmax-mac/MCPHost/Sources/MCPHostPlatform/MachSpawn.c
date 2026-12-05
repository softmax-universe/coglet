#include "MCPHostPlatform.h"
#include <errno.h>
#ifdef __APPLE__
#include <mach/mach.h>
#include <mach/task_special_ports.h>
#endif

int mcp_host_drop_registered_ports(void) {
#ifdef __APPLE__
    return mach_ports_register(mach_task_self(), NULL, 0) == KERN_SUCCESS ? 0 : EIO;
#else
    return 0;
#endif
}

int mcp_spawn_check_registered_ports(void) {
#ifdef __APPLE__
    mach_port_array_t ports = NULL;
    mach_msg_type_number_t count = 0;
    if (mach_ports_lookup(mach_task_self(), &ports, &count) != KERN_SUCCESS) return EIO;
    int rc = 0;
    for (mach_msg_type_number_t i = 0; i < count; ++i) {
        if (ports[i] != MACH_PORT_NULL) {
            rc = EACCES;
            (void)mach_port_deallocate(mach_task_self(), ports[i]);
        }
    }
    if (count) (void)vm_deallocate(mach_task_self(), (vm_address_t)ports, count * sizeof(mach_port_t));
    return rc;
#else
    return 0;
#endif
}

int mcp_spawn_reset_mach_ports(posix_spawnattr_t *attributes) {
#ifdef __APPLE__
    int rc = posix_spawnattr_setspecialport_np(attributes, MACH_PORT_NULL, TASK_BOOTSTRAP_PORT);
    if (rc == 0) {
        rc = posix_spawnattr_setexceptionports_np(attributes, EXC_MASK_ALL | EXC_MASK_CRASH | EXC_MASK_CORPSE_NOTIFY,
            MACH_PORT_NULL, EXCEPTION_DEFAULT, THREAD_STATE_NONE);
    }
    return rc;
#else
    (void)attributes;
    return 0; // No Mach rights on portable test hosts.
#endif
}
