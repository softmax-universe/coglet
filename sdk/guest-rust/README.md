# Rust guest SDK (default ABI 1.0)

## Opt-in asynchronous adapter reads (ABI 1.2)

Feature `async-read` exposes `ReadRequest`, `Context::read(&ReadRequest)` and
`Host::stage_read`. It uses the separately admitted `coglet_v0.read(ptr, len)`
import. Select manifest version `1.2` and execution profile `guest-read-1.2`.
Run `cogletd` with `native-engine` and configure a native schedule in the
trusted setup. Default ABI 1.0/1.1 guests cannot import `read`. Combining the
read profile with the database profile is unsupported and fails closed.
See the [ABI 1.2 contract](../../spec/abi-1.2.md) for daemon configuration and
custody rules.

The request contains `id`, `surface`, `capability`, `args`, absolute runtime
`deadline` and `correlation_id`. It carries no owner or authority. The runtime
binds the request to the executing coglet and its original admitted source pins.
`Context::read` returning success means only staged; propagate handle failures
so an aborted guest cannot publish a staged read. Native SDK hosts must explicitly
implement `stage_read`; the default implementation denies access.

The result arrives later in `/data/inbox.jsonl` as an event whose kind is
`runtime.read_reply` and whose `correlation_id` is the original request value.
Its payload is either `{id, ok: true, snapshot, value}` or
`{id, ok: false, error: {code, message, retryable: false}}`. Negative codes are
`permission_denied`, `deadline_exceeded`, `unavailable` or `invalid_argument`;
the sanitized message is `Guest read unavailable`. A normal `runtime.inbox`
wake announces the committed result. There is no synchronous return value,
permission refresh, automatic resampling after uncertain exposure, or network
access. Guest applications remain responsible for consuming their inbox and
matching result IDs; no camera/image or product-specific API is added here.

## Opt-in database extension (in progress)

The default feature set and `Host` target plain ABI 1.0. Feature `database` adds
`database::{DbHost, Client, DbError}` and `Context::database()` only for a host
implementing both boundaries. Wasm uses synchronous `coglet_v0.db` with separate
input/output allocations and a 65,540-byte output buffer. Typed generated
requests/replies retain uint64 values and deterministic CBOR. Reply framing,
shape, cell/cursor UTF-8 byte limits, whole-page bounds and operation/ID bindings
are checked. Typed DB errors are distinct from host return-code errors.

Every success is **provisional**. Always propagate errors out of handle; there is
no guest commit, migration or authority acquisition API. Host units must enforce
poisoning/call counts and rollback independently of this untrusted guest client.
Locally rejected requests never invoke the host and are not host calls; local
checks cannot replace host validation. This feature does not make existing
plain ABI engines admit DB guests. The database manifest and records use ABI 1.1;
the `coglet_v0` import namespace is unchanged. Factory's supplemental real Wasm/SQLite probe and
proof boundaries are documented in `coglets/factory/README.md`.


Write a synchronous entry point, build a **cdylib** for `wasm32-wasip1`, and
export a bounded unshared memory. No command-style `main`/`_start` is used.

```rust,ignore
use coglet_guest_rust::{coglet, Context, Event, Host, HostError};

#[coglet]
fn wake<H: Host>(ctx: &mut Context<'_, H>, events: &[Event]) -> Result<(), HostError> {
    let id = ctx.next_id()?;
    ctx.timer(&id, ctx.logical_time.checked_add(1000).ok_or(HostError::InvalidArgument)?)
}
```

The macro exports `abi_alloc(u32)->u32` and
`handle(u32,u32,u64,u64,u64)->i32`. Unsigned arguments are Wasm bit patterns.
Allocation buffers remain live through `handle`, including when the host makes
multiple allocations. Entry decoding strictly validates deterministic CBOR,
nonempty batches and each common event; malformed inputs return nonzero without
calling user code. All retained buffers are cleared when handle returns. The
engine MUST instantiate afresh for every wake (a returned error is an abort,
not a request to retry the same instance).

`Context` provides `timer`, `emit`, `llm`, `log` with generated types. It validates
and encodes before passing bytes to `Host::call`, then maps 1–4 to typed errors
and preserves reserved status values. Success only means **staged**, never
surface acceptance/provider completion. `llm` accepts only `llm.complete`.
`next_id` hashes recorded seed, trace-local step and local call index to 128 bits;
the runtime still enforces lifetime uniqueness. Trace resets must preserve an
appropriate seed/identity/ID policy; this function is not an exactly-once claim.

Use `Context::read_file`/`write_file` under the ABI's restricted `/code`, `/data`,
`/logs` mounts. WASI implements these with `std::fs`; native mock hosts provide
a transactional overlay (defaults deny access). This keeps the same reference
guest code usable natively without touching an ambient host `/data`. Ordinary
`std::fs` remains available to WASI-only guests. Persistence/rollback, identity/grant checks, inbox validation/cursors,
provider replies and commit/outbox durability remain runtime/application duties.
No synchronous surface-read or network API is exposed by this SDK.

## Build and test

From the repository root:

```sh
cargo test -p coglet-guest-rust --locked
bash sdk/guest-rust/build-guests.sh
uv run --with-requirements sdk/guest-rust/tests/requirements.txt python3 sdk/guest-rust/tests/test_wasm.py -v
```

`build-guests.sh` builds the standalone echo/counter packages to
`target/guests/wasm32-wasip1/release/coglet_{echo,counter}.wasm`, with declared
maximum 256 pages (16 MiB), matching their manifests. Use this driver rather
than an unbounded raw `cargo build`. Rust CI runs it and uploads both artifacts.

For raw compiled Face/browser-work preparation inputs, run
`bash sdk/guest-rust/build-compiled-pair.sh` from any working directory. It writes
`target/compiled-pair/wasm32-wasip1/release/coglet_{face,browser_work}.wasm`
(or the explicit `CARGO_TARGET_DIR`) with the same 256-page bound. A raw
`cargo build --manifest-path ...` from the repository root does not discover
nested guest `.cargo/config.toml` files. Retain these original bytes and the
exact source/toolchain/lock/compiler recipe for protected `prepare-compiled-pair`;
that command applies authenticated R3 and preflights both rewritten members
through engine admission before publishing recipes. This build alone supplies
neither qualification, signatures, registration nor installation authority.

Generated validation uses deterministic schema/cache maps and no-std regex on
Wasm: otherwise randomized caches call forbidden `random_get`. The SDK binds
wasi-libc's internal clock syscall symbol to an unconditional Wasm trap, because
the unused futex timeout path otherwise retains a banned `clock_time_get`
import. It never supplies fake time or broadens host access. Tests inspect the
actual modules for forbidden imports and execute the real allocation/entry/host
paths; toolchain changes must keep those tests green. WASI `_initialize` may be
called once by a reactor loader; no start section or `_start` is permitted.

## Proof boundaries

The Python Wasmtime host is a supplemental export test, not runtime qualification.
`conformance/abi/reference-guests.json` is the shared `guest-reference` profile:
exact CBOR requests/responses run through the harness's framed pipe bridge and
`sdk/guest-rust/examples/reference_conformance.rs`. Run it with either `mock` or
`wamr` as the final adapter argument. Both execute the same reference `wake` code:
MockEngine registers fixed opaque module keys and fresh metered native guests;
WAMR loads the actual built Wasm bytes. Neither reads fixture names or expected
responses. Files are an in-memory overlay and failed attempts discard calls and
writes. Counter persistence is checked by supplying the prior committed snapshot
to a fresh instance. This test adapter is NOT the runtime journal/durable WAL,
capability catalog, or a complete WASI implementation. Native compute is explicitly
cooperative simulation, never native preemption/RSS measurement.

```sh
cargo build --locked -p coglet-guest-rust --example reference_conformance
for engine in mock wamr; do
  conformance/run --suite abi --peer-role guest-reference --impl "python3 conformance/engine/adapter.py target/debug/examples/reference_conformance $engine" --junit "target/reference-$engine.xml"
done
```

Non-reference runtime/journal cases are reported as unsupported-role skips, not
passing claims. Existing `abi.step` is still a separate runtime-script seam.
The build driver applies the existing R3 NaN transform before publication; WAMR
independently validates the transformed bytes without an admission exemption.
Both manifests select `wamr-2.4.3-fast-cumulative-v1`; native simulation selects its
own Engine metadata mode rather than claiming WAMR accounting. Manifests use
fixture-only `test.echo`, permitted by the frozen binding spec. Production must
replace fixture identities and install a trusted catalog, schemas and grants.
