#ifndef COGLET_RUNTIME_H
#define COGLET_RUNTIME_H

#include <stdarg.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#include <stdint.h>
#include <stddef.h>
typedef struct coglet_surface_link coglet_surface_link;
typedef struct coglet_runtime_instance coglet_runtime_instance;

/**
 * Encoded trusted-local Work recovery file/frame ceiling. Full original signed
 * install history embeds code bytes; this is not the ordinary Work wire limit.
 */
#define MAX_WORK_RECOVERY_BYTES ((32 * 1024) * 1024)

/**
 * Raw `/code` bytes admitted into a WAL snapshot. Hex encoding roughly doubles
 * durable size; the WAL transaction cap is 64MiB.
 */
#define MAX_CODE_BYTES ((8 * 1024) * 1024)

#define READINESS_VERSION 2

/**
 * Maximum raw bytes represented by one stream entry; larger appends split.
 */
#define MAX_ENTRY_BYTES 32768

#define SURFACE_MAX_FRAME 1048576

#define SURFACE_QUEUE 128

#if defined(COGLET_RUNTIME_TEST_HOOKS)
/**
 * Per-link test hold at the optional recv pump boundary. A finite watchdog
 * and independent release avoid using close/stop concurrently with a handle.
 */
typedef struct PumpHold PumpHold;
#endif

typedef const void *CF;

#if defined(COGLET_RUNTIME_TEST_HOOKS)
/**
 * Install a per-link optional-pump hold and return independently owned control.
 * # Safety
 * The live link must have exclusive custody. Release/join its worker before
 * close. Install once per experiment; release is sticky, not re-armable. The
 * returned control must be freed exactly once after all users join.
 */
const struct PumpHold *coglet_surface_test_hold(coglet_surface_link *link);
#endif

#if defined(COGLET_RUNTIME_TEST_HOOKS)
/**
 * # Safety
 * `hold` is a live control returned by test_hold, not yet freed.
 */
void coglet_surface_test_release(const struct PumpHold *hold);
#endif

#if defined(COGLET_RUNTIME_TEST_HOOKS)
/**
 * # Safety
 * Same control custody as test_release. Does not access the surface handle.
 */
size_t coglet_surface_test_entries(const struct PumpHold *hold);
#endif

#if defined(COGLET_RUNTIME_TEST_HOOKS)
/**
 * # Safety
 * All control users and the ABI worker must be joined; free exactly once.
 */
void coglet_surface_test_free_hold(const struct PumpHold *hold);
#endif

#if defined(COGLET_RUNTIME_TEST_HOOKS)
/**
 * Bounded JSON diagnostic capture, with ordinary recv size/copy conventions.
 * Snapshot does not call tick, pump, or refresh any protocol receipt clock.
 * Join the worker first. An in-flight call is recorded only at return/unwind;
 * the independent hold control, not this link snapshot, observes its entry.
 * # Safety
 * Same exclusive link/buffer custody and nonaliasing as coglet_surface_recv.
 */
int32_t coglet_surface_test_timings(coglet_surface_link *link, uint8_t *out, size_t cap, size_t *n);
#endif

/**
 * Supervisor status: 0 running, 1 stopped, -2 new guest failure or caught panic.
 * Historical failed batches are never replayed by Restart.
 */
int32_t coglet_runtime_status(void);

/**
 * Start/recover from trusted JSON {wal, setup, native_schedule?, trusted_extension_catalog?}.
 * The optional closed catalog record is {json, sha256}; pins cover exact UTF-8 bytes.
 * A caught panic requires closing every link and calling stop before restart.
 * # Safety
 * `config` references `n` readable immutable bytes for this call.
 */
int32_t coglet_runtime_start(const uint8_t *config, size_t n);

/**
 * Stop only after all links close. Returns 1 while links hold the runtime.
 * Poisoned service state is discarded, NEVER unpoisoned for continued execution.
 */
int32_t coglet_runtime_stop(void);

/**
 * Configure the process's immutable supervisor binding from UTF-8 JSON.
 * Repeating identical configuration is idempotent; replacing identity requires
 * a new runtime process. This is NOT a surface wire message.
 * # Safety
 * `config` must reference `n` readable bytes for this call, with no concurrent mutation.
 */
int32_t coglet_runtime_configure(const uint8_t *config, size_t n);

/**
 * Open an unnegotiated link in the already-configured runtime.
 * # Safety
 * `out` must be null or point to writable, aligned storage for one handle pointer.
 */
int32_t coglet_surface_open(uint32_t abi_version, coglet_surface_link **out);

/**
 * Copy and validate one deterministic CBOR message. No caller pointer is retained.
 * # Safety
 * `link` must be a live handle, exclusively accessed for the call; `cbor` must
 * reference `n` readable bytes without concurrent mutation. No calls after close.
 */
int32_t coglet_surface_send(coglet_surface_link *link, const uint8_t *cbor, size_t n);

/**
 * Poll one response; short buffers and size queries do not dequeue it.
 * # Safety
 * `link` must be live and exclusively accessed. `n` points to writable usize.
 * `out` points to `cap` writable bytes, or is null with cap=0 for size query.
 * Output buffers must not alias the handle or each other.
 */
int32_t coglet_surface_recv(coglet_surface_link *link, uint8_t *out, size_t cap, size_t *n);

/**
 * Apply disconnect and free the handle. Null is a no-op. Fenced links are
 * discarded without calling into uncertain service state.
 * # Safety
 * Non-null `link` must be a live handle from open, with no concurrent access.
 * The handle must never be used again, including a second close.
 */
void coglet_surface_close(coglet_surface_link *link);

#if defined(COGLET_RUNTIME_TEST_HOOKS)
/**
 * TEST BUILDS ONLY: inject an unwind while holding both runtime ownership and
 * service locks, exercising the poisoned-state path through an actual C entry.
 * Not present in ordinary release artifacts; never exposed as guest authority.
 */
int32_t coglet_runtime_test_panic(void);
#endif

/**
 * Create an opaque independent stopped instance from immutable binding JSON.
 * Clears non-null out before validation. Returns 0, -1 invalid, -2 panic.
 * # Safety
 * config references n immutable bytes; out is null or writable pointer storage.
 */
int32_t coglet_runtime_instance_create(const uint8_t *config,
                                       size_t n,
                                       coglet_runtime_instance **out);

/**
 * Start/recover using the same trusted JSON/catalog schema as runtime_start.
 * # Safety
 * instance is null or live and exclusively held with its links; config is readable for n bytes.
 */
int32_t coglet_runtime_instance_start(coglet_runtime_instance *instance,
                                      const uint8_t *config,
                                      size_t n);

/**
 * Status: 0 running, 1 stopped, -1 null, -2 guest failure or caught panic.
 * # Safety
 * instance is null or live with serialized access.
 */
int32_t coglet_runtime_instance_status(coglet_runtime_instance *instance);

/**
 * Stop this owner only. Returns 1 with any live links, -1 null, 0 stopped.
 * After panic, close all owned links then stop before restarting.
 * # Safety
 * instance is null or live and exclusively held along with its links.
 */
int32_t coglet_runtime_instance_stop(coglet_runtime_instance *instance);

/**
 * Stop and free; null is a successful no-op. Returns 1 with live links without
 * freeing the handle. The handle is consumed only on a 0 return.
 * # Safety
 * Non-null instance is live and exclusively held with its links; no reuse after 0.
 */
int32_t coglet_runtime_instance_destroy(coglet_runtime_instance *instance);

/**
 * Open a link bound exclusively to this owner. Use the existing send/recv/close.
 * Clears non-null out before validation. ABI version is 1.
 * # Safety
 * instance is null or live, exclusively held with its links; out is null or writable pointer storage.
 */
int32_t coglet_surface_open_instance(coglet_runtime_instance *instance,
                                     uint32_t abi_version,
                                     coglet_surface_link **out);

#if defined(COGLET_RUNTIME_TEST_HOOKS)
/**
 * TEST BUILDS ONLY: inject an unwind holding this owner's service locks.
 * # Safety
 * instance is null or live and exclusively held with its links.
 */
int32_t coglet_runtime_instance_test_panic(coglet_runtime_instance *instance);
#endif

extern int coglet_mcp_peer_owns_socket(int fd, int pid);

extern void CFRelease(CF value);

extern size_t CFGetTypeID(CF value);

extern size_t CFStringGetTypeID(void);

extern uint8_t CFStringGetCString(CF value, char *buffer, ptrdiff_t size, uint32_t encoding);

extern CF CFStringCreateWithBytes(CF allocator,
                                  const uint8_t *bytes,
                                  ptrdiff_t len,
                                  uint32_t encoding,
                                  uint8_t external);

extern CF CFDataCreate(CF allocator, const uint8_t *bytes, ptrdiff_t len);

extern CF CFDictionaryCreate(CF allocator,
                             const CF *keys,
                             const CF *values,
                             ptrdiff_t count,
                             CF key_callbacks,
                             CF value_callbacks);

extern size_t CFDictionaryGetTypeID(void);

extern ptrdiff_t CFDictionaryGetCount(CF dictionary);

extern CF CFDictionaryGetValue(CF dictionary, CF key);

extern size_t CFNumberGetTypeID(void);

extern uint8_t CFNumberGetValue(CF number, int32_t kind, void *value);

extern int32_t SecCodeCopySelf(uint32_t flags, CF *result);

extern int32_t SecCodeCopyGuestWithAttributes(CF host, CF attributes, uint32_t flags, CF *result);

extern int32_t SecRequirementCreateWithString(CF text, uint32_t flags, CF *result);

extern int32_t SecCodeCheckValidity(CF code, uint32_t flags, CF requirement);

extern int32_t SecCodeCopyStaticCode(CF code, uint32_t flags, CF *result);

extern int32_t SecCodeCopySigningInformation(CF code, uint32_t flags, CF *result);

#endif  /* COGLET_RUNTIME_H */
