// Test-only owner of temporary Mach inheritance markers. Never shipped.
#include <mach/mach.h>
#include <stdlib.h>

struct saved_state {
    mach_port_t marker;
    mach_port_array_t registered;
    mach_msg_type_number_t registered_count;
    exception_mask_t masks[EXC_TYPES_COUNT];
    mach_port_t ports[EXC_TYPES_COUNT];
    exception_behavior_t behaviors[EXC_TYPES_COUNT];
    thread_state_flavor_t flavors[EXC_TYPES_COUNT];
    mach_msg_type_number_t count;
    int exceptions_saved;
    int registered_saved;
};

void mcp_mach_fixture_restore(void *opaque) {
    struct saved_state *s = opaque;
    if (!s) return;
    if (s->registered_saved) {
        if (mach_ports_register(mach_task_self(), s->registered, s->registered_count) != KERN_SUCCESS) abort();
        for (mach_msg_type_number_t i = 0; i < s->registered_count; ++i) {
            if (s->registered[i] != MACH_PORT_NULL) mach_port_deallocate(mach_task_self(), s->registered[i]);
        }
        if (s->registered_count) vm_deallocate(mach_task_self(), (vm_address_t)s->registered,
            s->registered_count * sizeof(mach_port_t));
    }
    if (s->exceptions_saved) {
        for (mach_msg_type_number_t i = 0; i < s->count; ++i) {
            if (task_set_exception_ports(mach_task_self(), s->masks[i], s->ports[i],
                s->behaviors[i], s->flavors[i]) != KERN_SUCCESS) abort();
            if (s->ports[i] != MACH_PORT_NULL) mach_port_deallocate(mach_task_self(), s->ports[i]);
        }
    }
    if (s->marker != MACH_PORT_NULL) {
        mach_port_deallocate(mach_task_self(), s->marker);
        mach_port_mod_refs(mach_task_self(), s->marker, MACH_PORT_RIGHT_RECEIVE, -1);
    }
    free(s);
}

void *mcp_mach_fixture_install(int seed_registered) {
    struct saved_state *s = calloc(1, sizeof(*s));
    if (!s) return NULL;
    s->count = EXC_TYPES_COUNT;
    // Only alter a single exception class, restoring the original exact state.
    if (task_get_exception_ports(mach_task_self(), EXC_MASK_BREAKPOINT,
        s->masks, &s->count, s->ports, s->behaviors, s->flavors) != KERN_SUCCESS) goto fail;
    s->exceptions_saved = 1;
    if (mach_ports_lookup(mach_task_self(), &s->registered, &s->registered_count) != KERN_SUCCESS) goto fail;
    s->registered_saved = 1;
    if (mach_port_allocate(mach_task_self(), MACH_PORT_RIGHT_RECEIVE, &s->marker) != KERN_SUCCESS) goto fail;
    if (mach_port_insert_right(mach_task_self(), s->marker, s->marker, MACH_MSG_TYPE_MAKE_SEND) != KERN_SUCCESS) goto fail;
    if (task_set_exception_ports(mach_task_self(), EXC_MASK_BREAKPOINT, s->marker,
        EXCEPTION_DEFAULT, THREAD_STATE_NONE) != KERN_SUCCESS) goto fail;
    if (seed_registered && mach_ports_register(mach_task_self(), &s->marker, 1) != KERN_SUCCESS) goto fail;
    return s;
fail:
    mcp_mach_fixture_restore(s);
    return NULL;
}
