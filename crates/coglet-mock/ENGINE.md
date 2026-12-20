# Native simulation engine

`coglet_mock::engine::MockEngine` implements the shared `coglet_engine::Engine`.
Register exact opaque module bytes with a `NativeModule::new(initial, maximum,
factory)`. Each `Instance::handle` constructs a fresh `NativeGuest` from the
factory inside the original deadline. `ClosureGuest` adapts a Rust `FnMut`; a
custom `NativeGuest` can additionally simulate initialization and allocation.
`load`/`instantiate` never execute a factory or guest. A module's initial and
maximum pages must both fit the admitted limits, including re-instantiation
with different limits. Unknown bytes and unsupported modes fail closed.

## Trust and accounting

This is **not a Wasm interpreter, security sandbox, native preemption mechanism,
or production engine qualification**. Trusted factories, closures and Host
implementations must not block, access ambient I/O or hide mutable per-instance
state in shared captures. Put per-step state in the fresh guest. The consuming
Instance prevents ordinary instance reuse; Rust cannot prevent a trusted factory
from sharing an Arc or accessing process globals.

The sole mode is `coglet-simulation-explicit-v1`. All phases share one StepBudget
and one absolute deadline. Charge native work with `Context::charge`; safe points
check elapsed time. Metadata reports `deadline_interrupt=false`. A runaway native
loop that does not call a safe point cannot be interrupted. The compute admission
envelope deliberately uses positive signed-i32 units like the shared suite, but
units are explicit native simulation work, not WAMR instructions. No cross-engine
usage or cutoff equality is claimed.

Linear memory is zeroed per step and bounded in 64 KiB pages. Guest reads/writes
are checked copies; growth beyond the declared maximum returns -1 unchanged.
`reserve_runtime` charges simulated non-linear storage cumulatively;
`check_stack` checks a caller-declared peak. These **do not bound native RSS,
allocator overhead, or the actual Rust call stack**.

Event copy-in and each Host-visible GuestMemory read/write debit the same
aggregate host-byte allowance (including WASI result writes). Invalid pointers
abort; Host-memory faults latch even if a Host ignores its Result. Native guest
memory operations themselves are local simulated operations, not host I/O.
`coglet_v0` import names, argument widths and ranges are checked before Host
entry. `proc_exit`, including zero, unconditionally aborts before Host policy.
Other host operations and restricted WASI/file policy belong to the runtime's
trusted Host; no ambient filesystem implementation is provided here. Callers
must stage transactional effects and discard them on failed StepOutcome, as the
shared trait requires. Nonzero return, explicit errors and unwinding panics fail
the step; `panic=abort` cannot be caught.

## Instant-mode observation/action ticks

`MockEngine::instant_tick(identity, observation, timing, limits)` is the first,
mock-only slice of the decision-model idea (#343), not a new Wasm ABI or a
production decision-model adapter. Register a native policy with the existing
`NativeModule` API. The helper runs it through ordinary Engine load,
instantiate and handle with a fresh guest and the unchanged per-step compute,
memory, host-copy and absolute wall-deadline limits.

The input is `Some(nonempty observation bytes)` from a retained recording (up to
16 KiB); the caller resolves any frame reference to those exact bytes before
entry. Missing, empty or oversized observations fail before the factory runs.
In this helper only, `StepInput.events` carries those opaque bytes rather than
common-event CBOR; step, logical_time and seed are zero. Each tick is independent:
this slice has no recurrent state, stale-frame queue or adaptive thinking.

The policy must emit exactly one nonempty JSON object (up to 16 KiB) using
`Context::call("coglet_v0", "emit", ...)`. This is an opaque mock action payload,
not validation or authorization of a common wire action. The helper's restricted
Host refuses all other imports, including `llm` / `llm.complete`, and never calls
a Provider. Duplicate emits and ignored Host errors fail the whole step. No
missing observation/action can fall back to a model. Actions are staged locally:
a failed step returns no record or action; a successful step returns an
`InstantStep`, without dispatching any input to a device.

`InstantStep::jsonl()` returns a compact LF-terminated JSON line with exactly
`{observation_digest, action, timing}`. The digest is lowercase SHA-256 of the
exact retained observation bytes, not of a frame URL or JSON reserialization.
Append each returned line to a caller-owned log in observation order. No file is
opened and no persistence/durability guarantee is added by the helper.

`InstantTiming { elapsed_us, budget_us }` is caller-supplied recorded simulation
timing: budget must be positive and elapsed must not exceed it. It is not a
measurement of live inference, GPU latency or wall-clock execution. Actual
execution still has the independent real Engine deadline and cooperative
safe-point limitations described above. `replay_instant_tick` re-executes the
native policy from the retained observation and compares the digest, action,
timing and exact JSONL bytes. Expected actions never feed execution. Missing
recordings, tampering, noncanonical lines and output mismatches fail closed;
replay neither queries a model nor dispatches actions. This format is separate
from the runtime's durable ABI journal.

Named unit tests in `src/engine.rs`: `instant_mode_tick_emits_action_without_llm`,
`jsonl_step_log_replays_to_same_digests`, `missing_observation_refuses_closed`,
and `instant_tick_enforces_limits_and_atomic_staging`.

## Shared black-box suite

```sh
cargo test --locked -p coglet-mock
cargo build --locked -p coglet-mock --example mock-conformance
conformance/run --suite engine --impl 'python3 conformance/engine/adapter.py target/debug/examples/mock-conformance' --junit target/mock-engine.xml
```

The registry uses the same `conformance/engine/cases.json` and CBOR bridge as
WAMR. The test-only adapter's `qualified` alias resolves explicitly to simulation
mode and reports `simulation=true`. `examples/native-fixtures.json` pins only
exact **input** module bytes; handwritten native guests implement fresh globals,
cooperative runaway work, allocation work, checked growth, and bad pointers.
Execution selects by bytes, never the incoming symbolic fixture name. Unknown,
mutated, forbidden-import/signature/start bytes have no registered native guest.
This is refusal by exact native allowlist, not proof of Wasm structural checking.
The adapter never reads expected responses or case outputs. AOT requests are
refused, never executed or advertised as qualified.

Tests in `tests/engine.rs` independently exercise factory admission, fresh closure
state, full-width inputs, cumulative phase charges, deadline preservation, memory
and host-byte bounds, all four imports, explicit runtime/stack reservations,
panics and recovery. Shared-suite success qualifies these simulations only; it
does not replace the real engine's M1 gates.
