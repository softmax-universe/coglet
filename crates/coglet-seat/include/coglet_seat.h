/* Coglets as the players of an in-process game. See the crate README.
 *
 * One seat may be used by one thread at a time. Different seats may be used on
 * different threads at once. No function keeps a pointer it was given.
 *
 * The first coglet_seat_open installs handlers for SIGSEGV, SIGBUS, SIGILL and
 * SIGFPE, which turn a guest's faults into stopped steps. A program that needs its
 * own must install them earlier: the library passes on every fault that is not a
 * guest's. Replacing them later lets a guest end the program. */
#ifndef COGLET_SEAT_H
#define COGLET_SEAT_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct CogletSeat CogletSeat;

/* What coglet_seat_output reads. */
enum {
    COGLET_SEAT_ACTION = 0,      /* common::action record, CBOR */
    COGLET_SEAT_LLM_REQUEST = 1, /* abi::llm-request record, CBOR */
    COGLET_SEAT_LOGS = 2,        /* index 0 only, also after a stopped step */
    COGLET_SEAT_ERROR = 3        /* index 0 only, UTF-8, empty when there is none */
};

/* Load a package and seat it. `wasm` and `manifest` are the step.wasm and
 * manifest.json of the package, `config` the game's limits as JSON (`Config` in
 * src/lib.rs). Seats with equal package and config share the compiled code.
 * Returns NULL and writes a NUL-terminated reason to `error` when the package is
 * refused. A hostile package can take 7 seconds and 1 GB to compile, or more, since
 * the check for slow code is an estimate. Load every package before the game starts,
 * and first in a separate process with limits if it comes from a stranger. */
CogletSeat *coglet_seat_open(const uint8_t *wasm, size_t wasm_len,
                             const uint8_t *manifest, size_t manifest_len,
                             const uint8_t *config, size_t config_len, uint64_t seed,
                             char *error, size_t error_cap);

/* 1 when the package's manifest subscribes to this kind of event, else 0. */
int32_t coglet_seat_subscribes(const CogletSeat *seat, const uint8_t *kind, size_t kind_len);

typedef struct {
    CogletSeat *seat;      /* each seat at most once in a call */
    const uint8_t *events; /* a nonempty CBOR array of common::event records */
    size_t events_len;
    int32_t stopped; /* set to 0 when the step committed and 1 when it was stopped */
} CogletSeatTurn;

/* Run one step of every seat, on as many threads as there are processors for this
 * process, and return when all have ended. The calling thread is one of them and
 * needs `stack_bytes` of the config and 256 KiB more. The results do not depend on
 * the threads. A stopped step has no effects and does not harm the seat. */
void coglet_seat_step_all(CogletSeatTurn *turns, size_t count, uint64_t logical_time);

/* An output of the latest step, or NULL past the last one. The bytes are valid
 * until the next call that takes a non-const seat. */
const uint8_t *coglet_seat_output(const CogletSeat *seat, int32_t kind, size_t index,
                                  size_t *len);

/* Fuel used by the latest step. */
uint64_t coglet_seat_compute(const CogletSeat *seat);

/* Processor time of the latest step in microseconds, also when it was stopped. Fuel
 * does not bound time well: 12 million units can take 1 ms or over 100 ms. A game that
 * must keep pace should limit this over many steps. It varies between runs. */
uint64_t coglet_seat_time_us(const CogletSeat *seat);

void coglet_seat_close(CogletSeat *seat);

#ifdef __cplusplus
}
#endif
#endif
