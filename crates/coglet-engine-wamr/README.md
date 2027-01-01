# WAMR engine

`Wamr::interpreter()` implements `coglet_engine::Engine`. `load` validates bytes
and limits without executing guests. `instantiate` creates a one-shot descriptor
(`WamrInstance::preflight` tries its native load and instance, then drops them);
`Instance::handle` instantiates a **fresh native instance**, runs initialization,
allocation and handle under ONE allowance/deadline, then discards instance state.
There is no persistent guest instance to accidentally reuse after a failed call.

Any number of modules stay loaded at once, and different modules execute in
parallel on different threads. The first step of a `Module` loads it into WAMR;
it stays loaded until the last `Module` clone or unexecuted instance is dropped.
Each `load` call returns an independent module, even for equal bytes.

- **One module, one turn.** Steps of the same `Module` and its clones take turns,
  because they share one bounded allocator pool: with two at once, whether a guest
  fits in `runtime_bytes` would depend on timing. Load the bytes again for a
  Coglet that must run in parallel with another copy of itself. Waiting for a turn
  never renews the absolute deadline.
- **Fresh state.** Each execution still creates new globals, memory, tables,
  instance and execution environment. Page and stack grants are passed afresh. A
  changed `runtime_bytes` unloads the module before loading it again; a failed
  load, instance or environment leaves that module unloaded and touches no other.
- **Separate pools.** WAMR has one process-wide allocator hook. The bridge points
  it, per thread, at the pool of the module being used, so one module cannot use
  another's memory. WAMR's own global state is created once and kept for the life
  of the process. No process-wide lock is held while a guest or its host callbacks run.
  Loading, and WAMR's own bookkeeping around an execution, take short ones.
- **Import policy.** The native import registry holds every import, so a module
  that imports `db` or `read` is refused at instantiation unless the engine's
  policy allows it, in addition to the admission check.
- **Callbacks.** A `Host` callback may drop any other module, or wait for another
  thread that runs one. Running a guest from inside a callback on the same thread
  is refused with `Error::Trap`. A panic outside the caught callback poisons only
  the module it happened in, which then fails closed.

Instances are destroyed only after the watchdog joins and before the module's turn
ends.

## Build and accounting policy

Builds require CMake, a C/ASM compiler, curl and tar. `build.rs` fetches WAMR commit
`0e47872fb4e57833dbeccf7c312a406fa2dac2bc` (2.4.3), checks archive SHA-256
`3d051b3c332813aa217f59ac6b3e46bba1de892c915c4a6b54db9983640bbca7`, and builds it
with the committed `native/CMakeLists.txt`. No environment-provided libiwasm is
accepted. The authenticated archive is cached in Cargo's OUT_DIR. Source is
re-extracted before each rebuild so stale local patches cannot accumulate.

Compute mode: **`wamr-2.4.3-fast-cumulative-v1`**.
Build ID: **`0e47872fb4e57833dbeccf7c312a406fa2dac2bc+cumulative-v1`**.
This pinned policy contains FIVE explicit source changes:

1. Fast-interpreter accounting decrements `exec_env->instructions_to_execute`
   directly, rejects nonpositive remaining counts, and retains the exact remaining
   count across exported calls AND nested guest function calls. Upstream's setter
   alone only initializes a call-local counter and cannot prove this contract.
2. Native instantiation executes **no guest hooks**. Reactor `_initialize` (or
   standalone `__wasm_call_ctors` if no reactor initializer exists) runs explicitly
   after installing the meter/watchdog. Legacy `__post_instantiate` is unqualified
   and rejected; Wasm start sections are forbidden by the ABI.
3. On Apple arm64 macOS, ordinary non-executable mappings do not request
   `MAP_JIT`. Upstream requests it even for interpreter linear-memory data;
   hardened-runtime apps without `allow-jit` reject that allocation before any
   guest instruction. Explicit executable mappings retain upstream behavior;
   this does not qualify JIT/AOT or a future RW-to-RX lifecycle. No signing
   entitlement or memory/budget policy is relaxed. The native
   `darwin_hardened::hardened_interpreter_maps_guest_data_without_jit_authority`
   regression signs and verifies its own hardened subprocess with no JIT or
   unsigned-executable-memory entitlement, checks live `CS_RUNTIME`, and executes
   actual guest-memory reads with positive compute and exact host-byte usage.
4. Creating and destroying an allocator pool does not write all of it. The bridge
   supplies zeroed pools, so a loaded module costs the pages it uses rather than
   its whole `runtime_bytes`.
5. An execution environment leaves its cluster under the cluster's lock. Upstream
   omits the lock, but other threads search every cluster.

These are build-specific fast-interpreter units, NOT portable Wasm opcode fuel.
FFI budgets are strictly positive signed i32 and never truncated. Exhaustion
prevents another guest call. The watchdog is cancellable and joined BEFORE native instance destruction on all
paths, including unwinding. Native host callbacks are trusted, cooperative,
bounded/cancellable and must never wait for network. Same-thread reentry returns
an error rather than waiting for its own turn.
A guest termination flag cannot preempt arbitrary blocking trusted host code.

The default feature selects the interpreter. `aot` selects an unsupported default
mode; it does not compile/execute unqualified AOT, pretend wall time is compute,
or permit shared memory. `Wamr::aot()` fails admission even on malformed bytes.
`Wamr::interpreter()` remains explicit when both features are built.

## Memory/stack boundaries

- Initial AND declared maximum linear pages are checked before native execution;
  memory is unshared wasm32 with exactly one exported `memory`. Growth is also
  capped by WAMR's page limit. Zero, imported/unbounded memory and over-grants fail.
- `runtime_bytes` provisions WAMR's **non-linear allocator pool** (including module
  metadata and execution-stack allocations) plus two copies of the module bytes:
  the admitted original and WAMR's writable loader backing. Both byte lengths are
  checked and subtracted before allocating the remaining pool. The bound is per
  loaded module, so a process needs up to `runtime_bytes` for each. Linux linear memory uses mmap, not
  this pool, and is bounded separately by the page grant. The regression test
  exhausts metadata with many tiny functions, not a misleading linear-page test.
- `stack_bytes` bounds the interpreter execution stack. Native watchdog stack is
  fixed at 128 KiB. Rust immutable proof/parser/event buffers, owner/context
  structs, thread bookkeeping and caller-owned host state
  are separate; this is **not a total process RSS/OS stack limit**. A runtime that
  requires a total RSS/process cap must provide qualified process isolation or
  refuse that route. Never advertise an EO1 128 MiB native RSS result from QEMU.
- Aggregate `host_bytes` charges event copying and every successful import-memory
  read/write. Pointers use widened range checks; copies cannot expose native
  addresses or outlive a callback. Memory faults are sticky even if a host callback
  accidentally ignores a returned error.

## Admission and integration

Production validation pins R1/R2/R5 features and import signatures. No imported
memory, threads, SIMD, memory64, components or start section. The four ABI imports
and the restricted WASI table are wired only to the supplied `Host`; libc/WASI
ambient filesystem, clocks, randomness and environment are compiled OUT.
`proc_exit`, including zero, always aborts rather than delegating to host policy.

For R3 the validator requires the exact canonical-NaN instruction sequence after
every specified f32/f64 producer, not an untrusted custom-section assertion or an
identity transform. Positive/negative tests cover all listed producers; the SAME
NaN tests execute on x86_64 and ARMv7 QEMU. This validates incoming rewritten code;
it does not implement the hub's separate publish-time transform/provenance gate.

`Host` must use pinned recorded admission state and transactional overlays, enforce
filesystem mount/descriptor/capability rules, recompute results on replay, and
**discard every staged effect on any failed StepOutcome**. The engine never
injects recorded host returns or directly commits/dispatches effects. Runtime
journal durability and filesystem semantics remain with their respective crates.

## Verification

```sh
cargo test --locked -p coglet-engine -p coglet-engine-wamr
cargo test --locked -p coglet-engine-wamr --no-default-features --features aot
cargo build --locked -p coglet-engine-wamr --example wamr-conformance
conformance/run --junit target/engine-registered.xml
rustup target add armv7-unknown-linux-gnueabihf
CARGO_TARGET_ARMV7_UNKNOWN_LINUX_GNUEABIHF_LINKER=arm-linux-gnueabihf-gcc \
CARGO_TARGET_ARMV7_UNKNOWN_LINUX_GNUEABIHF_RUNNER='qemu-arm -L /usr/arm-linux-gnueabihf' \
cargo test --locked -p coglet-engine-wamr --target armv7-unknown-linux-gnueabihf -- --test-threads=1
```

The existing platforms spike's `armv7-qemu` CI job runs these real crate tests in
addition to its historical spike. Supported build targets are Linux x86_64 and
ARMv7 GNU hard-float/QEMU; other targets fail closed at build time. iOS and actual
EO1/sysroot/RSS acceptance are not claimed by this crate's current qualification.
