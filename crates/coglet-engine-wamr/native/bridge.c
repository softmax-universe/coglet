#include "wasm_export.h"
#include "wasm_exec_env.h"
#include "wasm_runtime.h"
#include <stdint.h>
#include <stdlib.h>
#include <stdio.h>
#include <string.h>
#include "mem_alloc.h"
#include <pthread.h>

/* One loaded module with its own bounded allocator pool. Any number may be
 * loaded, and different ones may execute on different threads at once. The Rust
 * module lease serializes all use of ONE of these. Loader backing stays writable
 * and alive until unload. Instances and execution environments are NEVER cached. */
typedef struct {
    uint8_t *backing;
    void *pool;
    mem_allocator_t heap;
    wasm_module_t module;
    int required_policy;
} Loaded;
typedef struct {
    Loaded *owner;
    wasm_module_inst_t instance;
    wasm_exec_env_t env;
} Context;

/* WAMR has one process-wide allocator hook. Every bridge entry that can allocate
 * or free selects the module's own pool for its duration, and restores the
 * previous one: a host callback may unload an unrelated module. Runtime-global
 * state is allocated once, with no pool selected, from the system heap. */
static __thread mem_allocator_t current_heap;
static mem_allocator_t select_heap(mem_allocator_t heap) {
    mem_allocator_t previous = current_heap;
    current_heap = heap;
    return previous;
}
static void *pool_malloc(unsigned int size) {
    return current_heap ? mem_allocator_malloc(current_heap, size) : malloc(size);
}
static void *pool_realloc(void *ptr, unsigned int size) {
    return current_heap ? mem_allocator_realloc(current_heap, ptr, size) : realloc(ptr, size);
}
static void pool_free(void *ptr) {
    if (current_heap) mem_allocator_free(current_heap, ptr);
    else free(ptr);
}

/* Observations for tests only. */
static uint64_t loads, live;
static __thread uint32_t failure_stage;
uint64_t ce_loads(void) { return __atomic_load_n(&loads, __ATOMIC_SEQ_CST); }
uint64_t ce_live(void) { return __atomic_load_n(&live, __ATOMIC_SEQ_CST); }
uint32_t ce_failure_stage(void) { return failure_stage; }

extern uint32_t ce_host_call(void *state, const char *module, const char *name,
                             uint64_t *args, uint32_t argc);
static void coglet_call(wasm_exec_env_t env, uint64_t *args) {
    wasm_module_inst_t inst = wasm_runtime_get_module_inst(env);
    void *state = wasm_runtime_get_custom_data(inst);
    const char *name = wasm_runtime_get_function_attachment(env);
    if (!state) { wasm_runtime_set_exception(inst, "missing coglet host"); return; }
    args[0] = ce_host_call(state, "coglet_v0", name, args, 2);
}
static void coglet_db_call(wasm_exec_env_t env, uint64_t *args);
static NativeSymbol coglet_symbols[] = {
    {"timer", coglet_call, "(ii)i", "timer"},
    {"emit", coglet_call, "(ii)i", "emit"},
    {"llm", coglet_call, "(ii)i", "llm"},
    {"log", coglet_call, "(ii)i", "log"},
};
static NativeSymbol coglet_read_symbols[] = {
    {"read", coglet_call, "(ii)i", "read"},
};
static NativeSymbol coglet_db_symbols[] = {
    {"db", coglet_db_call, "(iiii)i", "db"},
};
static void coglet_db_call(wasm_exec_env_t env, uint64_t *args) {
    wasm_module_inst_t inst = wasm_runtime_get_module_inst(env);
    void *state = wasm_runtime_get_custom_data(inst);
    if (!state) { wasm_runtime_set_exception(inst, "missing coglet host"); return; }
    args[0] = ce_host_call(state, "coglet_v0", "db", args, 4);
}
typedef struct { const char *name; uint32_t argc; } WasiImport;
#define IMPORT(name, sig, argc) static WasiImport wasi_##name = {#name, argc};
#include "wasi.def"
#undef IMPORT
static void wasi_call(wasm_exec_env_t env, uint64_t *args) {
    wasm_module_inst_t inst = wasm_runtime_get_module_inst(env);
    void *state = wasm_runtime_get_custom_data(inst);
    WasiImport *import = wasm_runtime_get_function_attachment(env);
    if (!state) { wasm_runtime_set_exception(inst, "missing coglet host"); return; }
    args[0] = ce_host_call(state, "wasi_snapshot_preview1", import->name, args, import->argc);
}
static NativeSymbol wasi_symbols[] = {
#define IMPORT(name, sig, argc) {#name, wasi_call, sig, &wasi_##name},
#include "wasi.def"
#undef IMPORT
};
void ce_set_host(Context *c, void *state) {
    wasm_runtime_set_custom_data(c->instance, state);
}
void ce_host_abort(Context *c) { wasm_runtime_set_exception(c->instance, "coglet host aborted"); }

static pthread_once_t runtime_once = PTHREAD_ONCE_INIT;
static int runtime_ready;
#define REGISTER(module, symbols) \
    wasm_runtime_register_natives_raw(module, symbols, sizeof(symbols) / sizeof(symbols[0]))
/* The runtime and its native registry live as long as the process, and the
 * registry is read-only once this returns. */
static void runtime_start(void) {
    RuntimeInitArgs init = {0};
    init.mem_alloc_type = Alloc_With_Allocator;
    init.mem_alloc_option.allocator.malloc_func = (void *)pool_malloc;
    init.mem_alloc_option.allocator.realloc_func = (void *)pool_realloc;
    init.mem_alloc_option.allocator.free_func = (void *)pool_free;
    if (!wasm_runtime_full_init(&init)) return;
    wasm_runtime_set_log_level(0);
    runtime_ready = REGISTER("coglet_v0", coglet_symbols)
        && REGISTER("coglet_v0", coglet_read_symbols)
        && REGISTER("coglet_v0", coglet_db_symbols)
        && REGISTER("wasi_snapshot_preview1", wasi_symbols);
}

void ce_unload(Loaded *m) {
    if (!m) return;
    if (m->module) {
        mem_allocator_t previous = select_heap(m->heap);
        wasm_runtime_unload(m->module);
        select_heap(previous);
        __atomic_sub_fetch(&live, 1, __ATOMIC_SEQ_CST);
    }
    if (m->heap) mem_allocator_destroy(m->heap);
    free(m->pool);
    free(m->backing);
    free(m);
}
/* The registry holds every import, so a module names the policy bits it needs. */
static int required_policy(wasm_module_t module) {
    int required = 0;
    int32_t count = wasm_runtime_get_import_count(module);
    for (int32_t i = 0; i < count; i++) {
        wasm_import_t import = {0};
        wasm_runtime_get_import_type(module, i, &import);
        if (!import.module_name || !import.name || strcmp(import.module_name, "coglet_v0")) continue;
        /* WAMR also resolves a name without its leading underscore. */
        const char *name = import.name + (import.name[0] == '_');
        if (!strcmp(name, "db")) required |= 1;
        if (!strcmp(name, "read")) required |= 2;
    }
    return required;
}
Loaded *ce_load(const uint8_t *bytes, uint32_t len, uint32_t runtime_bytes) {
    /* WAMR's loader rewrites one global dispatch-table pointer on each load. */
    static pthread_mutex_t loader = PTHREAD_MUTEX_INITIALIZER;
    failure_stage = 1;
    pthread_once(&runtime_once, runtime_start);
    /* Charge the admitted original and the loader's writable copy to the bound. */
    if (!runtime_ready || len > runtime_bytes / 2 || runtime_bytes - 2 * len < 1024)
        return NULL;
    uint32_t pool_bytes = runtime_bytes - 2 * len;
    Loaded *m = calloc(1, sizeof(*m));
    if (!m) return NULL;
    m->backing = malloc(len);
    /* The allocator relies on this being zeroed; see build.rs. */
    m->pool = calloc(1, pool_bytes);
    if (!m->backing || !m->pool) goto fail;
    memcpy(m->backing, bytes, len);
    m->heap = mem_allocator_create(m->pool, pool_bytes);
    if (!m->heap) goto fail;
    char error[256] = {0};
    mem_allocator_t previous = select_heap(m->heap);
    pthread_mutex_lock(&loader);
    m->module = wasm_runtime_load(m->backing, len, error, sizeof(error));
    pthread_mutex_unlock(&loader);
    select_heap(previous);
    if (!m->module) goto fail;
    m->required_policy = required_policy(m->module);
    __atomic_add_fetch(&loads, 1, __ATOMIC_SEQ_CST);
    __atomic_add_fetch(&live, 1, __ATOMIC_SEQ_CST);
    failure_stage = 0;
    return m;
fail:
    ce_unload(m);
    return NULL;
}

void ce_destroy(Context *c) {
    if (!c) return;
    mem_allocator_t previous = select_heap(c->owner->heap);
    if (c->env) wasm_runtime_destroy_exec_env(c->env);
    if (c->instance) wasm_runtime_deinstantiate(c->instance);
    select_heap(previous);
    free(c);
}
Context *ce_create(Loaded *m, uint32_t stack_size, uint32_t pages, int import_policy) {
    failure_stage = 2;
    /* The argument is a policy bitset: DB=1, staged read=2. No combined ABI. */
    if (import_policy < 0 || import_policy > 2 || (m->required_policy & ~import_policy))
        return NULL;
    Context *c = calloc(1, sizeof(*c));
    if (!c) return NULL;
    c->owner = m;
    char error[256] = {0};
    struct InstantiationArgs2 *args = NULL;
    mem_allocator_t previous = select_heap(m->heap);
    if (wasm_runtime_instantiation_args_create(&args)) {
        wasm_runtime_instantiation_args_set_default_stack_size(args, stack_size);
        wasm_runtime_instantiation_args_set_max_memory_pages(args, pages);
        wasm_runtime_instantiation_args_set_host_managed_heap_size(args, 0);
        c->instance = wasm_runtime_instantiate_ex2(m->module, args, error, sizeof(error));
        wasm_runtime_instantiation_args_destroy(args);
    }
    if (c->instance) {
        failure_stage = 3;
        c->env = wasm_runtime_create_exec_env(c->instance, stack_size);
    }
    select_heap(previous);
    if (!c->env) {
        ce_destroy(c);
        return NULL;
    }
    failure_stage = 0;
    return c;
}
void ce_set_budget(Context *c, int budget) {
    wasm_runtime_set_instruction_count_limit(c->env, budget);
}
int ce_remaining(Context *c) { return c->env->instructions_to_execute; }
int ce_has(Context *c, const char *name) { return wasm_runtime_lookup_function(c->instance, name) != NULL; }
int ce_call(Context *c, const char *name, uint32_t argc, uint32_t *argv) {
    wasm_function_inst_t f = wasm_runtime_lookup_function(c->instance, name);
    if (!f) return -1;
    mem_allocator_t previous = select_heap(c->owner->heap);
    int ok = wasm_runtime_call_wasm(c->env, f, argc, argv) ? 1 : 0;
    select_heap(previous);
    return ok;
}
void ce_terminate(Context *c) {
    mem_allocator_t previous = select_heap(c->owner->heap);
    wasm_runtime_terminate(c->instance);
    select_heap(previous);
}
int ce_valid(Context *c, uint32_t ptr, uint32_t len) { return wasm_runtime_validate_app_addr(c->instance, ptr, len); }
uint64_t ce_memory_size(Context *c) {
    wasm_memory_inst_t mem = wasm_runtime_get_default_memory(c->instance);
    if (!mem) return 0;
    uint64_t pages = wasm_memory_get_cur_page_count(mem);
    uint64_t bps = wasm_memory_get_bytes_per_page(mem);
    if (bps != 0 && pages > UINT64_MAX / bps) return UINT64_MAX;
    return pages * bps;
}
// Copy under WAMR's exception lock: terminate may overwrite its internal
// buffer concurrently. Never expose a borrowed pointer to that mutable buffer.
int ce_copy_exception(Context *c, char *output, uint32_t capacity) {
    if (!output || capacity < EXCEPTION_BUF_LEN) return -1;
    return wasm_copy_exception((WASMModuleInstance *)c->instance, output) ? 1 : 0;
}
int ce_write(Context *c, uint32_t ptr, const uint8_t *bytes, uint32_t len) {
    if (!wasm_runtime_validate_app_addr(c->instance, ptr, len)) return 0;
    if (len) memcpy(wasm_runtime_addr_app_to_native(c->instance, ptr), bytes, len);
    return 1;
}
int ce_read(Context *c, uint32_t ptr, uint8_t *bytes, uint32_t len) {
    if (!wasm_runtime_validate_app_addr(c->instance, ptr, len)) return 0;
    if (len) memcpy(bytes, wasm_runtime_addr_app_to_native(c->instance, ptr), len);
    return 1;
}
