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
access. No camera/image or product-specific API is added here.

`read_reply::{Cursor, Reply}` supplies an opt-in bounded consumer. Retain the
original `ReadRequest` in the guest filesystem when staging it. On the later
wake, load `Cursor::load(ctx)` and call
`cursor.consume(ctx, wake, installed_owner, &original_request)?`. It reads at
most 1 MiB per line in 4096-byte chunks, validates canonical JSONL and the
embedded schemas, and binds index, announced ID, source, correlation and original
request ID. UTF-8 and full-width integers survive decoding. Unknown/mismatched
rows fail rather than being skipped. One consumer owns the cursor; applications
with mixed inbox kinds must provide their own dispatcher.

A successful consume writes `/data/read_reply_cursor.cbor` through the existing
transactional mount. Propagate every error from the handler: neither the cursor
nor follow-up effects commit on abort. `Reply::Positive` carries snapshot/value;
`Reply::Negative` carries only the sanitized nonretryable code. A positive reply
is data, not permission to act: validate the application's expected answer before
staging any follow-up. Never resample a negative or uncertain read.

The compilable [read-reply guest](tests/explicit_state/read_reply.rs) retains its
request, checks the exact positive observation before staging one witness read,
and records a negative locally without follow-up. Its owner/surface constants
are explicit local fixture configuration, not discovered authority. The existing
daemon socket fixture compiles this Rust guest to Wasm, applies R3 and runs it:

```sh
cargo test --locked -p coglet-guest-rust --features async-read
cargo test --locked -p coglet-runtime --features native-engine --test device daemon_usage::guest_read
```

The native target requires the installed `wasm32-wasip1` toolchain and cached
locked dependencies; missing compilation is a failure, not a skipped test.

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

Guests that run many times a second can write `#[coglet(raw)]` and take the encoded
batch as `&[u8]`. `cbor::events` reads it in place and `Context::emit_raw` sends an
action whose arguments a `cbor::Writer` encoded and returns its id. Neither validates: the host does.

`Context` provides `timer`, `emit`, `llm`, `log` with generated types. It validates
and encodes before passing bytes to `Host::call`, then maps 1–4 to typed errors
and preserves reserved status values. Success only means **staged**, never
surface acceptance/provider completion. `llm` accepts `llm.complete` and `llm.chat`
([ADR-0055](../../docs/adr/0055-llm-chat-gateway.md)).
The `chat` module provides typed `llm.chat` builders and a persisted multi-wake
`AgentLoop` state machine over `/data/`, `llm.reply`, `Action`, `action.outcome`,
and `runtime.timer`. With the `trim` feature, setting `ChatConfig::trim` (default
`None`) sends repeated and superseded tool results as one-line stubs while the
saved history keeps them; see `ToolResultTrim` for the warm-prefix cut.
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

## Caller-owned attention context (no host dependency)

`attention_context::AttentionContext` is an opt-in pure helper, not live-router
integration. Supply already-authorized system/presence text, recent events and
explicitly recorded notes; it never calls a model, retrieves memory, injects a
prompt, writes an archive, or defines `attention.note` wire/manifest fields.

`apply(logical_us, &Operation)` accepts monotonic caller logical microseconds.
Recent events expire only beyond the inclusive age limit and evict oldest-first
to fit count, UTF-8 bytes and supplied tokens. Each successful note append clears
all recent events and returns displaced notes oldest-first in `evicted_notes`;
archival is an explicit caller decision. Retain original events in your journal
if needed. This utility does not attest that archival succeeded.

Each fragment is nonempty and at most 8192 UTF-8 bytes and 8192 positive supplied
tokens. `Limits` validates positive finite tier bounds (32768 bytes/tokens,
256 events, 32 notes, at most one hour recent age). Tokens include caller-supplied
separators; no tokenizer is hidden. `context()` concatenates system, presence,
oldest-to-newest notes, then events verbatim, with a hard 81920-byte/token ceiling.
Event and note IDs are independent positive strictly increasing u64 sequences;
high-water marks reject duplicates even after eviction. Note ranges are inclusive
and must satisfy `from_us <= through_us <= logical_us`. Every refusal preserves
state, time, expiry and borrowed inputs. Replay the initial configuration plus
successful operations to reproduce context and returned archival candidates.

Executable usage and adversarial qualification:

```sh
cargo run --locked -p coglet-guest-rust --example attention_context
cargo test --locked -p coglet-guest-rust --test attention_context
cargo build --locked -p coglet-guest-rust --target wasm32-wasip1
```

No persistence across guest instantiations is automatic: the caller must explicitly
retain/replay its authorized operations through the existing application lifecycle.
This bounded utility does not close the broader two-timescale router idea (#342).

## Local legal-menu decisions (no host dependency)

`decision` is an optional-to-use, always available local utility, including with
`--no-default-features` and on Wasm. It does not add a capability, provider binding,
wire type, host import or provider/guest qualification. The caller supplies a
recorded answer (and parses/binds it to the original question); these helpers do
not call a model, access credentials/network/files, retry, or execute anything.

`LegalMenu` borrows complete caller-owned candidates and returns the exact selected
reference. Menus follow existing host Choice conventions: 2..=255 labels, distinct
and nonempty, each at most 1024 UTF-8 bytes. A single candidate is rejected rather
than silently bypassing a decision. Labels compare exactly without normalization.
The caller owns candidate legality and current grants, and must recheck them at
effect execution. Menu construction is not a security validation.

`ChoiceAnswer` is only a local view, not a serialized SDK protocol. It checks that
the chosen label was offered, that the distribution covers every label exactly
once and sums to 1_000_000, and that all raw values are integer millionths in
0..=1_000_000. Thresholds use checked `Probability`; equality passes. Confidence
is backend-reported, not measured calibration. Map decoding/wrong-kind failures
to `AnswerError::Malformed`, and backend errors to `AnswerError::Backend`.
Failures and low confidence return only `Selection::Fallback(reason)`: baseline,
escalation and effect execution are explicit caller decisions, not callbacks.

This working local example uses only caller-supplied recorded data; no host or
provider is involved (also exercised as a Rust doctest):

```rust
use coglet_guest_rust::decision::{ChoiceAnswer, LegalMenu, Probability, Selection};

// Complete legal candidates prepared by the caller, not model-authored actions.
let candidates = [("hold", [0, 0]), ("move", [1, 0])];
let menu = LegalMenu::new(&candidates).unwrap();
let recorded_distribution = [("hold", 100_000), ("move", 900_000)];
let recorded_answer = ChoiceAnswer {
    choice: "move",
    probabilities: &recorded_distribution,
    confidence: 900_000,
};
let selected = match menu.select(Ok(recorded_answer), Probability::new(800_000).unwrap()) {
    Selection::Selected(candidate) => candidate,
    Selection::Fallback(_reason) => &candidates[0].1, // explicit scripted baseline
};
assert!(std::ptr::eq(selected, &candidates[1].1));
// No action has run. Recheck legality/grants before any caller-owned execution.
```

`route_noul` uses certainty `max(P(true), P(false))` like the host but preserves
truth as `NoulSelection::Confident(bool)`. A confident false is not approval;
neither result grants authority. Unlike the host's generic confidence-only `route`,
this guest helper deliberately uses a stricter tie policy: the exactly ambiguous
500_000 always falls back, including at thresholds 0 and 500_000. The host can
route that same tie as `Act`; this helper never invents a truth value for it.
Malformed/backend failures and insufficient certainty
also return explicit fallback. All helper outcomes replay deterministically from
the same inputs. The complete idea in #349 includes capabilities/providers and
other primitives which this local helper does not implement.

## Recorded Noul screening before Choice

`noul_screen` is opt-in local composition, not a capability or provider binding.
`screen_noul` compares raw recorded P(true) to a checked threshold inclusively,
matching surface SDK screening (not `route_noul` certainty). Even threshold zero
or a 500_000 tie can recommend proceeding; that is never truth or authorization.

`screen_menu` requires an explicit legal menu of 2..=255 candidates, exact unique
nonempty UTF-8 labels of at most 1024 bytes, and exactly one recorded `NoulReply`
per label (at most 255). Malformed/duplicate/missing/unknown answers and invalid
probabilities refuse the entire batch. Recorded errors escalate atomically;
below-threshold P(true) skips that candidate. All validation precedes output.
Outputs borrow payloads and labels, with at most 255 entries / 261120 referenced
label bytes; candidate payloads are not copied or size-inspected. These are local
values, not serialized messages. Callers map decoding/wrong-kind failures to
`AnswerError::Malformed` and bind recordings to their own original questions.

Survivors retain caller order regardless of reply order. `ScreenedMenu::select`
uses existing `LegalMenu` Choice validation on only those survivors, returning the
original candidate reference. It never invents a tie winner or auto-selects a
singleton: zero/one survivors escalate with `Fallback::LowConfidence`. A separate
caller-recorded Choice must cover precisely the survivor labels. Failed/low-
confidence Choice retains existing fallback; no provider calls, execution,
callbacks, grants, ambient time/randomness or new host imports are involved.

Run the [caller-owned menu example](examples/noul_screen.rs) offline with
`cargo run --locked -p coglet-guest-rust --example noul_screen`. The caller still
owns legality, recording and execution-time permission checks. This implements
only the local screening composition from #349, not its whole provider/capability
proposal.

## Explicit state (<= 4 KiB)

`explicit_state::ExplicitState` is one deterministic slot of round-trip-critical
invariants (bindings, coordinates, pending obligations): a text-keyed map of
profile values (no floats/bytes/tags) whose canonical CBOR encoding is capped at
`MAX_BYTES` (4096). `set` refuses an over-cap result and leaves the state
unchanged; `Context::save_explicit_state` re-checks before any host write, so a
refused write never replaces the stored slot. The slot lives at the fixed path
`/data/explicit_state.cbor` (never caller-supplied), so a guest reaches only its
own namespace through the host's `/data` mount. `load_explicit_state` requires
bounded host reads and propagates host errors. Oversized, non-canonical or
malformed bytes fail closed. An absent slot is empty.

`Context::llm_with_explicit_state` accepts a single text `input.prompt` or
a pair of text fields, `input.system` and `input.user`. It appends a newline and
`<explicit_state encoding="cbor-hex">…</explicit_state>` to `prompt` or `user`,
respectively. Each canonical CBOR byte appears in order as two lowercase hex
digits. Decoding the text between the tags reproduces the stored bytes exactly.
At the slot limit, the hex payload is 8192 text bytes plus the delimiters and
newline. The provider counts the complete suffix against its prompt-byte limit.
An incompatible input or failed staging leaves the caller's request untouched.
A successful save stages a file write for the host to commit.

The separate host integration test runs the compiled SDK guest under the native
runtime and exercises the real HTTP provider's offline request preparation.

```sh
bash sdk/guest-rust/tests/explicit_state/run.sh
```

## History-driven tool presentation (value-only)

`tool_deferral::project` is an opt-in public guest utility, distinct from the
adapter SDK catalog APIs. Supply an exact `Catalog`/expected `Revision`, logical
`now`, optional previous time, bounded `History` and explicit tool-ID pins.
It neither calls `Host` nor changes ABI imports, grants, runtime defaults or
provider behavior. It does not load or validate schema encodings: supply already
validated, nonempty bytes. Catalog/history/revision assertions are not authority.
Execution and provider disclosure still require ordinary independent admission.

Only complete revision-bound history can prove an optional tool unused in the
inclusive `[start, end]` window (`end == now`). Missing or incomplete history
preserves every full schema. Required, pinned and invoked tools always stay full;
all remaining tools become names-only entries, even with spare budget. Entries
sort by exact UTF-8 tool identity, independent of catalog/pin order. Duplicate or
unknown IDs, mismatched revisions, invalid/rollback times and exceeded bounds
refuse the entire projection, including malformed incomplete histories.

`Limits::default()` defines hard ceilings; callers may lower every bound (zero
is valid). Input-byte accounting counts all supplied string/schema occurrences.
Output accounting counts catalog ID + revision once, each tool ID once, and each
emitted schema once. It excludes caller serialization/escaping/separators and is
not a token estimate. `full_payload_bytes` may exceed the output budget when the
projected view fits. If all names plus mandatory schemas cannot fit, the result
is `MandatoryEntriesDoNotFit`, never silent eviction/truncation. The original
schema slices are borrowed unchanged. Explicitly pin a deferred ID in a later
projection to show its supplied schema; there is no automatic schema fetch.

Runnable usage and focused acceptance (also buildable on Wasm):

```sh
cargo run --locked -p coglet-guest-rust --example tool_deferral
cargo test --locked -p coglet-guest-rust --test tool_deferral
cargo build --locked -p coglet-guest-rust --lib --target wasm32-wasip1
```

See [the example](examples/tool_deferral.rs) for complete-empty versus absent
history and explicit expansion. These are offline presentation/replay tests, not
runtime/provider execution or cache-hit qualification.

## Caller-owned reader-perspective values

`reader_perspective::render` takes a reader ID, explicit reader-local `Name`
bindings, structured `Segment` values, and an inclusive output-byte budget.
Only `Subject` is substituted: self becomes `You` at output start or after
exactly `. `, `! `, `? `, otherwise `you`; another subject needs a supplied
name or the entire render refuses with `Error::MissingName`. `Text` and
`QuotedLiteral` copy bytes unchanged, even braces, quotes and backslashes.
There is no prose find/replace, quote parsing, escaping or name inference.

This pure opt-in helper has no `Context`/host access, store, grants, runtime
hooks, provider calls or automatic prompt insertion. The caller must select
already-witnessed, authorized records and reader-specific names independently;
rendering is not membership or authorization. No IDs or bindings become durable.
The [runnable two-reader example](examples/reader_perspective.rs) uses explicit
caller-owned witnessed membership and asserts both outputs and missing-name
refusal. This is only a bounded SDK phase of the memory idea, not full recall,
sharing or forgetting acceptance.

Exact UTF-8 identity bytes are used without case folding/normalization. The
inclusive hard bounds are 128 bytes per ID, 256 per name, 256 bindings, 1024
segments, 16384 input bytes (sum of segment payloads, including subject IDs),
and 65536 rendered bytes. Binding input is separately bounded by its count and
field sizes. Empty display names and the same name for different IDs are legal;
duplicate binding IDs refuse even when unused or identical. Input strings are
Rust `str`: decode external bytes strictly with `str::from_utf8`, not lossily.
`output_limit` may lower the ceiling to zero but cannot raise it. All errors
return no output and mutate nothing; no truncation occurs. The module docs
specify validation precedence. Swift's byte bounds, opaque aliases and self
capitalization rule are retained; this structured API deliberately does not
claim parity with the adapter's text scanner or unknown-ID fallback.

```sh
cargo run --locked -p coglet-guest-rust --example reader_perspective
cargo test --locked -p coglet-guest-rust --test reader_perspective
cargo build --locked -p coglet-guest-rust --lib --target wasm32-wasip1
```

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
