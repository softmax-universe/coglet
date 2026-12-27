# coglet-surface-rust

Reference Rust SDK core for the Coglet surface protocol (spec-v0, protocols 0.1 and 0.2).
Not published. Transport adapters live in `src/transport.rs`; this crate is the core.

## Surface 0.2, extension catalog and runtime PID

Set `Config::versions` to `["0.2"]` or `["0.1", "0.2"]`. A supervisor may add a
product catalog with `Config::extension_catalog`, loaded through
`TrustedExtensionCatalog::from_pinned_bytes_with_profile(raw, sha256,
ContractProfile::Surface02)`. Its operations are advertised only when the
runtime selects 0.2 and exactly one coglet is bound. A backend emits catalog
events with `Native::Extension`. Actions whose output schema rejects `{}` are
withheld, because `Sink::complete` carries no result.

`Config::runtime_pid` makes `SocketConnection::connect` check the kernel-reported
peer PID before `hello`. Other transports ignore it.

## Socket backpressure

A runtime does not read while it runs a step. `SocketConnection` keeps unsent
bytes and gives up only after 3 s without write progress, as the Python and Go
transports do. Meanwhile it keeps reading, holds received frames back while 64
or more frames are unsent, and allows at most 128 queued frames. A later grant snapshot
or kill drops the unsent observations (and, for a kill, grant statements) that it
revokes; if one of them is half sent, the link closes.

## Caller-owned memory presentation

The optional [witnessed/shared memory-view projection](MemoryViewProjection.md)
filters already-authorized metadata by direct witnesses and current Shared groups.
It is advisory, not an authorization boundary; all supplied input must be
caller-authorized, even records excluded from the result. Run the offline
Ann/Bob/Cy departure example with
`cargo run --locked -p coglet-surface-rust --example memory_view_projection`.

## Caller-owned reader perspective

`reader_perspective::render(text, reader, &names)` renders explicit `{id}`
references in caller-owned text from one reader's point of view. It follows the
Swift, Python and Go renderers' rules and byte limits; its module documentation
has a two-reader example. It is pure: no recall, storage, authorization or prompt
injection. Named acceptance:
`cargo test --locked -p coglet-surface-rust --test reader_perspective`.

## Explicit caller-owned recall reinforcement

`recall_reinforcement::initialize_recall_reinforcement` creates a detached local
snapshot with zero uses: episodes start at one memory-day, facts at four, scaled
by weight/1000. `touch_recall(&snapshot, &["id"], now_ms, 1000)` explicitly returns
an updated snapshot; it never modifies the input. Pass cloned `row.record` values
to `recall_selection::select_recall` when selecting: selection alone is not use.

Touch validates every row (including untouched rows), every requested ID, time
and configuration before producing output. Duplicate/unknown IDs, malformed
records and backwards time are refused atomically. Keep the returned `clock_ms`,
even after an empty touch, to retain ordering. Same-time touches are allowed.
Growth uses the existing fixed-point chance formula and a ten-memory-year ceiling;
pinned rows update last-use and saturating `u32` uses without stability growth.
This is already-authorized caller data only: no persistence, host integration,
provider calls, grants, implicit reinforcement or retention decay/sweep.

Named acceptance:
`cargo test --locked -p coglet-surface-rust --test recall_reinforcement --test recall_selection`.

## Caller-owned think hygiene

`think_hygiene::Think` is the Rust counterpart of the Python, Go and Swift think
hygiene helpers: one opt-in, caller-owned, offline work budget and non-evicting
call history for a single think. `admit_tool`/`admit_tool_json` (call BEFORE
dispatch) refuse an identical repeated tool call (objects sort recursively;
integer-only JSON in `[-2^63, 2^64-1]`), `recall` returns explicit
"Recall found nothing." feedback, `charge_thinking` shares the budget with repair
turns, and `check_reply` stops three contiguous identical 1..=32-byte runs in the
whole accumulated reply (latched). Refusals never change budget, history or caller
inputs. No provider calls, persistence, ABI or wire change; not an authorization
mechanism. Named acceptance:
`cargo test --locked -p coglet-surface-rust --test think_hygiene` (replays the
shared `tools/think-hygiene-swift/Fixtures/recorded.json` recording).

## Use

```rust
let fx = AdapterFixture::parse(&json, None)?;               // trusted supervisor config
let backend = SemanticBackend::new(fx.speech, fx.expression); // or your qualified Backend
let mut surface = Surface::open(fx.config, state_dir, backend)?;
// `Surface` implements `transport::ControlPeer`; hand it to a transport.
let kill = surface.kill_switch();  // local, latched, any thread, native stop first
```

Configuration (`Config`, `GrantSpec`, `SpeechConfig`) comes only from the trusted
supervisor. Nothing in it is read from the wire; a claimed wire identity is never
authentication. Operator grants are intersected with what the backend implements.

## Optional local decisions (no provider or wire registration)

`decision` is a pure host-side utility, not a guest SDK or provider qualification.
The caller owns complete legal candidates, answer decoding/validation, recording,
freshness, grant checks and all effects. The helper never calls a backend, native
callback, fallback action, network or credential service, and never retries.
`Route::Ready` means selection only, not approval or execution authority.

A working local example (also compiled and run as the module's doctest):

```rust
use coglet_surface_rust::decision::{ChoiceAnswer, LegalMenu, Probability, Route};
let candidates = [("wait", String::from("hold position")),
                  ("move", String::from("move one legal square"))];
let menu = LegalMenu::new(&candidates).unwrap();
// The caller supplies this recorded answer. Nothing invokes a model.
let distribution = [("wait", 100_000), ("move", 900_000)];
let recorded = Ok(ChoiceAnswer { choice: "move", confidence: 900_000,
                                 probabilities: &distribution });
match menu.select(recorded, Probability::new(800_000).unwrap()) {
    Route::Ready(candidate) => assert!(std::ptr::eq(candidate, &candidates[1].1)),
    Route::Escalate(reason) => panic!("caller must handle fallback: {reason:?}"),
}
// Before an effect, recheck current legality and grants in caller-owned code.
```

Menus borrow the original candidates, without cloning or rebuilding them.
Following existing host decision conventions, 2..=255 labels are required (a
singleton is rejected); labels are distinct, nonempty, exact UTF-8 strings of at
most 1024 bytes. No trimming, normalization or implicit baseline is applied.
Confidence and thresholds are integer millionths, 0..=1_000_000, compared with
inclusive `>=`. Invalid bounds are rejected, never clamped. Reported confidence
is not evidence of calibrated accuracy.

`ChoiceAnswer` is a local projection, not a public wire type. API adjustment:
it now has a required `probabilities: &[(&str, u32)]` field with the complete
distribution over the offered labels, so there is no permissive label+confidence
entrypoint. `select` escalates as `Malformed` unless the distribution names each
offered label exactly once (no missing, extra or duplicate labels), every entry
is within 0..=1_000_000 and the entries sum to exactly 1_000_000 (summed without
overflow). The chosen label need not hold the maximum probability, and `confidence`
is checked separately. The caller still validates the answer's kind/fields and
maps missing, wrong-kind or undecodable results to `Err(AnswerError::Malformed)`
and backend failures to `Err(AnswerError::Backend)`. The helper checks raw
confidence, exact menu membership and the distribution itself. Errors and low
confidence produce only explicit `Route::Escalate` reasons; the caller chooses
whether/how to fall back.

For existing host `coglet-llm::decide::Journal::replay_bytes` recordings,
`LegalMenu::select_recorded_choice(question_name, recorded_bytes, threshold)`
(import `coglet_surface_rust::recorded_choice::RecordedChoiceMenu` for method syntax)
performs decoding and routes through the same menu validator. This opt-in helper
supports a complete single-question Choice result; wrong/missing kinds,
missing/extra/duplicate answers or distribution labels, invalid metadata and
non-integer probabilities are refused. Host recordings use exact integer
millionths, so no float normalization, quantization tolerance or sum repair is
applied. Duplicate JSON keys are rejected before any map can overwrite them.
Pass backend failures as `Err(AnswerError::Backend)`, without private error text.
A recording is not proof of freshness or authorization. Run the offline fixture
example and named acceptance tests (fixtures are not provider evidence):

```sh
cargo run --locked -p coglet-surface-rust --example recorded_choice
cargo test --locked -p coglet-surface-rust --test recorded_choice
```

`route_noul` takes a caller-supplied P(true), uses host-style certainty
`max(P(true), P(false))`, and returns `Route::Ready(true)` or
`Route::Ready(false)`. A confident false answer is not approval. An exact
P(true) = 500_000 tie always escalates as `LowConfidence`, even with a threshold
of 0..=500_000. No route result substitutes for application policy or
authorization.

Run the named local acceptance tests and executable example with:

```sh
CARGO_TARGET_DIR=/your/private/disposable-target cargo test --locked -p coglet-surface-rust
CARGO_TARGET_DIR=/your/private/disposable-target cargo clean
```

## Paired-order Choice evaluation (offline)

`paired_choice_eval::collect` takes complete caller-recorded forward/reverse
`ChoicePair`s and returns a single atomic JSONL string for the
[existing offline evaluator](../../tools/offline/eval.md). It reuses
`decision::LegalMenu` to validate both full distributions; it never calls a model,
executes a candidate, retries or schedules work. Caller-provided menus and input
bytes confer no authority: retain current freshness, legality, grants and effect
checks. This is opt-in and does not change ordinary decision routing.

Each pair must share an exact stable case ID and original state/question bytes
(excluding menu order). Menus must contain the same 2..=255 distinct candidate IDs
in exactly reversed order. Values are borrowed, not cloned, inspected or reordered
by the collector; IDs identify picks independently of position. The shared `correct`
label must be offered. Labels follow the report's stricter rule: 1..=128 Unicode
scalar values, not all whitespace, compared exactly without normalization.

The existing fixed-point `ChoiceAnswer` projection requires every offered label
exactly once, values and confidence in 0..=1,000,000, and total mass exactly
1,000,000. Map wrong-kind/undecodable records to `Malformed`, failed calls to
`Backend`; when projecting floating-point sources, reject nonfinite, negative or
out-of-range values before conversion, never clamp/cast them into valid integers.
Valid ties and low-confidence picks are retained as observed, with no argmax,
fallback, threshold filtering or calibration/position-bias improvement claim.

Batches require 1..=5,000 pairs with unique case IDs. Original input bytes
(counting both presentations) and emitted UTF-8 bytes are independently capped at
4 MiB. Any invalid pair or exceeded bound refuses the entire result without
mutating caller inputs. Output has only the report's five existing fields; original
input and distributions remain in caller custody, not exported in a new format.

Runnable recorded-data example and named acceptance tests (Python 3 required for
the actual report integration fixture):

```sh
cargo test --locked -p coglet-surface-rust --test paired_choice_eval
cargo run --locked -q -p coglet-surface-rust --example paired_choice_eval \
  | python3 -B -m tools.offline decision eval -
```

The example has two cases: one correct/incorrect pair scores zero and one
correct/correct pair scores one. The actual report must yield four records, two
complete pairs, one disagreement and `worse_accuracy: 0.5` (not 0.75).

## Supplied-count tool overhead (offline)

`tool_overhead::ToolOverhead::report` accounts for complete caller-owned request
catalogs and invocation records in a start-inclusive/end-exclusive logical window.
The module's executable doctest shows a full call. It validates the entire supplied
observation, even outside the window, before returning a report; errors publish no
partial result and never mutate inputs. Rows are sorted by tool identity. Repeated
calls count separately, and later use does not erase earlier unused exposure.

Fixed bounds: 10,000 requests, 128 tools and 256 invocations per request, 10,000
distinct tools, 128 ASCII bytes per identity, logical times up to 2^53-1, and
1,000,000,000 supplied tokens per schema. No files, tokenizer, trace/spend ledger,
provider calls, digest provenance or automatic tool deferral are involved. Counts
are caller-supplied; actual provider savings remain unknown (`None`).

Named acceptance: `cargo test --locked -p coglet-surface-rust --test tool_overhead`.

## Guarantees (tested)

- Every inbound and outbound message is deterministic CBOR validated against the
  generated `surface:` schema; frames over 1 MiB, wrong-direction and out-of-state
  messages are fatal before any effect.
- Operation input/output is validated against the pinned catalog (`spec/capabilities/bindings.json`);
  no URL is fetched.
- Admission order: kill latch, epoch, grant+expiry, direction, resources, args, deadline
  (exclusive, max 60 s ahead), queue/ledger bounds, speech state, backend preflight.
- Write-ahead ledger (`store.rs`): admission/rejection is fsynced before accept and
  effect; terminal result before outcome event. Exact retries replay the stored receipt;
  a different envelope for a used id is `conflict`. Exclusive state-dir ownership.
  Restart turns uncertain pending work into `failed/unavailable` (deduplicated, never
  replayed) and stops native effects. Lost ledger with a surviving identity, or an
  identity mismatch, refuses to open (provision a new surface identity).
- Kill latch is persistent, stops native I/O through `Backend::stop_all` independent of
  the control link, and no wire message can clear it; only `reset_kill` on a
  disconnected surface.
- Grant revocation/expiry fences native I/O and cancels admitted work before the new epoch
  is published; epoch is persisted first.
- Audio success comes only from the backend sink; the core only checks chunk order.

## Qualifications / open gates

- `SemanticBackend` is a semantic renderer (expression + config). It has no audio or
  display hardware and does not advertise `speech.speak_chunk`, `backchannel`, speech
  events or provider sessions. `speech.stop` always answers `not_found` there.
- Not implemented and never advertised: `speech.heard` / heard alignment, `speech.work_*`,
  heard-history, `llm.complete`, `runtime.inbox`, `test.echo`. Qualified native backends
  and the named S-speech gates in [`docs/reviews/spec-v0-m1-gates.md`](https://github.com/softmax-universe/coglet/blob/f91bf295ada3e4b2dcb470e4bbfc6e5c36c16ec6/docs/reviews/spec-v0-m1-gates.md) remain open;
  stream/session/tool state and the normalizer (`speech.rs`) are unit/integration tested
  only against `testing::ScriptedBackend`, a recording double, not real audio.
- The socket transport verifies OS peer UID and private filesystem permissions;
  in-process callers are trusted supervisor application code. The stdio fixture is
  test-only, not an authenticated network endpoint.

## Running the shared wire suite

```sh
cargo test --locked -p coglet-surface-rust -p coglet-mock
cargo clippy --locked -p coglet-surface-rust -p coglet-mock --all-targets -- -D warnings
cargo build --locked --release -p coglet-surface-rust -p coglet-mock --bins
conformance/run --junit target/conformance-registered.xml
```

The registry claims only the surface-under-test side (`peer_roles = ["runtime"]`):
all nine applicable cases run on reference and mock via the framed stdio adapter
and again through the actual in-process queue. The two runtime-under-test version
cases are explicitly skipped, not counted as surface passes. Real AF_UNIX peer
credentials, fragmented negotiation, effect, fatal-frame disconnect and a wrong
UID are additionally tested against `Surface` in `tests/socket_surface.rs`.
The C ABI wrapper's native callback probes do not qualify a real runtime ABI.

Native backends must check `ActionRequest.kill_fence` under the same device lock
as `stop_all` at the actual effect-start boundary. `id` is an opaque native
completion/cancellation token; `wire_id` is the caller's owner-scoped action ID.
Retain the immutable `Sink` when starting capture/provider work; never fetch the
latest binding inside a late callback. Grant renewal invalidates old senders.

A durable running marker is installed before negotiation. An unclean restart
stays stopped even if the kill file failed to persist; repairing storage and an
explicit local reset/fresh negotiation are required. Runtime pruning frees expired
receipts without discarding pending work. Deleting the entire state directory
loses the identity anchor too: supervisors MUST preserve it externally and must
not recreate a previously enrolled identity with a fresh directory. The SDK can
detect partial ledger loss, not destruction of all supervisor state.

Release fixture adapters emit `COGLET_CONFORMANCE_READY` on stderr after durable
startup. The registry harness waits under the existing connection/case watchdogs
before starting the unchanged 200ms first-frame deadline. Release optimization
alone previously left initialization charged to that protocol deadline. The
`surface-readiness` CI job proves the budget separation with 50 normal iterations
and paired slow-initial-fdatasync counterfactual/fixed runs; this does not attribute
the historical CI stalls to a particular storage or scheduler cause.
