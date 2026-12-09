# Face text-mode guest

Product-neutral deterministic controller using `sdk/guest-rust`. No persona,
model/provider selection, credentials, or raw audio. The baseline echoes a
non-whitespace terminal transcript; it does not call an LLM or emit expression
animations. The manifest requires the baseline speech/expression controls and
exclusive microphone/speaker ownership; grants and capture configuration remain
operator/host responsibilities.

## Router speech (`face.say`)

A router can ask the Face to speak by appending an inbox message whose event
kind is `face.say` and whose payload is exactly `{"text": "..."}` (non-blank, at
most 4096 UTF-8 bytes). The sender must be a router id (`hub:` plus 64 hex).
Only a host-materialized `runtime.inbox` wake lets the guest read
`/data/inbox.jsonl`; each row is consumed once, in index order, tracked by
`inbox_cursor` in `/data/face-state.json`. The reply is one
`speech.speak_chunk` (chunk zero, final true) on a fresh stream, carrying the
inbox event's correlation ID. Inbox corruption (missing newline, index gap,
sender differing from event source, non-canonical bytes, a wake past the
delivered rows) fails the step closed. A row that is not a well-formed router
`face.say` is skipped, so it cannot wedge the cursor. The Face never decides
what to say: the text is the router's. Used by the Mindister lane acceptance
test (Face → router → avatar).

## Installed identity

By default the Face's coglet id is the fixed `coglet:ccc…c` (`ID`). A router
that registers the Face under its own signing key installs
`/code/face/identity.json` as `{"coglet": "coglet:<64 hex>"}`; the Face then
uses that id for its `runtime.inbox` wakes and as the `coglet` of every
action. A present but malformed identity (wrong prefix or length, extra fields,
more than 256 bytes) fails the step closed; it never falls back to `ID`.

## Build and test

Run from this directory (so Cargo finds the local target configuration):

```sh
cargo test --locked
cargo build --locked --release --target wasm32-wasip1
```

Artifact: `target/wasm32-wasip1/release/coglet_face.wasm`.
The local compiler configuration declares maximum linear memory 16 MiB (256
pages), matching `manifest.json`. This is an independent Cargo workspace.

## Policy and persistence

- `speech.start` opens an utterance; partials advance its revision but never
  produce output. Only an increasing-revision `speech.end` for that currently
  started utterance can respond. Empty/whitespace finals close without output.
- Each response is one `speech.speak_chunk`, chunk zero and final true, on a fresh
  deterministic host-context stream ID distinct from the action ID. Text is an
  unchanged prefix of the transcript, capped at 4096 UTF-8 bytes at a scalar
  boundary. Inputs over the speech protocol's 16384-byte cap fail closed.
- Source sequence fences suppress duplicate/reordered events. Closed captures
  reject later duplicate finals; finals for a superseded utterance are ignored.
  This relies on the specified surface normalization: unique utterance IDs and
  ordered start/partial/end events. It is not an unlimited utterance-ID ledger.
- `speech.barge_in` acknowledges the native reflex without producing replacement
  speech. No output text, pending replay queue, or claim of heard text is retained.
  In duck mode the native stream may continue; the guest does not force stop.
- `/data/face-state.json` contains only per-source sequence/capture fences and the
  last committed host step. At most eight sources and 8192 encoded bytes are
  allowed. Source fences are never evicted: source exhaustion, invalid state or
  oversized state fails closed. Host steps must increase with persisted state;
  a reset step is rejected to prevent effect-ID reuse. Replay must restore the
  archived pre-step state and its original context.
- The runtime must atomically publish staged emits and filesystem changes, rolling
  both back on failure. Native tests use an in-memory transactional test host.

## S1 work availability and authority

`manifest.json` is the local speech-control profile used by the reusable Face
adapter and its C-ABI qualification. It deliberately does not subscribe to cloud
`speech.tool_call` or `speech.work_*` events: a subscription requires an advertised,
granted adapter operation, and an unsupported subscription prevents all guest
execution. The Softmax Realtime installer (`apps/softmax-mac/tools/install_speech_echo.py
--realtime-route ...`) explicitly provisions its session/work operations and
subscriptions instead. Neither profile installs an application consumer. Tool
handlers below remain fail-closed when an explicitly provisioned host delivers them.

`do`, `ask` and `remember` are **unavailable**, including dotted `face.*`
aliases. Their argument schemas are validated, but parsing and speech staging
are not application admission. A well-formed `speech.tool_call` receives
`speech.tool_result` with `ok = false` and common error `unavailable`; a
`speech.work_intent` receives `speech.work_result` with the original
`turn/call/epoch`, `status = "failed"` and the same common error. Malformed tool
arguments instead produce `invalid_argument`. No request/note is persisted.
The missing-installation error is nonretryable: repeating a voice request
cannot install authority. There is no provider `started` result, unsolicited
injected completion, fabricated answer or memory write. The adapter may deliver
the single terminal unavailable error through its existing result path.

The guest emits no `intent.request` and subscribes to no `intent.report`.
Unsolicited reports are ignored even with a hub-shaped source and matching
call ID. Publication mappings restored from older S1 state are discarded on
the next committed wake; this does not claim to cancel any external effect.
The speech adapter retains responsibility for tuple/grant validation,
deduplication, result publication and epoch cancellation. In particular a new
`speech.start` (as well as barge-in, including duck, close and revocation) fences
pending work under ADR-0010; this is not work that survives further conversation.
No application-side cancellation can be claimed without an admitted consumer.

### ADR-0051 compatibility and deferred gates

[ADR-0051 in PR #292](https://github.com/softmax-universe/coglet/pull/292)
(head reviewed here: `c950dec109a7c3dbb51c220807be9452ccafa373`) proposes an
application contract; it does not install a binding, executor or grant. S1's
previous handoff lacked the bound source/owner/executor/request/epoch and
retained receipt provenance needed to trust reports. Its summary-to-error
conversion also lost report errors. Consequently that speculative routing and
mapping are removed, not presented as an implementation of the proposed ADR.

Before enabling real work, the follow-up reviewed contract must supply a pinned
catalog, installed registered authorized consumer, durable admission/receipts,
report provenance and a finite timeout/unknown-effect path. `ask` additionally
needs an authorized reasoning service and disclosure custody; `remember` needs
an actor-authorized memory contract, not ADR-0048 administrator write access.
A configured app alias or a provider declaration is not an executor.

The proposed terminal mapping must be implemented only with that contract:
`working` is nonterminal; `succeeded` preserves the summary in a success map;
`failed`, `cancelled` and `needs_help` carry the report's common error unchanged
(the latter two require codes `cancelled` and `unavailable`). Unknown effects
must stay unknown and must not be blindly retried. No `intent.report` status is
currently accepted as evidence. Honest unavailable behavior is not an end-to-end
`do`/`ask`/`remember` execution proof or the ADR's future receipt/cancellation proof.

`tests/tools.rs` covers both unavailable speech paths and all three tools plus
aliases, malformed arguments/envelopes, canonical errors, legacy-state migration,
untrusted report statuses and no revival after the next turn. These tests use a
transactional in-memory guest host; they do not exercise provider injection,
native timing, acoustic behavior, adapter cancellation or an app consumer.

## FSF-4 unified mission projection

The opt-in server-side projection consumes FSF-3 mission `IntentReport` and
application-local `FeatureUpdate` messages. It does not reinterpret the frozen
ADR-0051 `intent.report` Work-result envelope or admit/cancel world work.
The baseline manifest and echo controller remain unchanged when unconfigured.

### Installation and input boundary

Use [projection-manifest.json](projection-manifest.json) instead of the baseline
manifest and install [projection.example.json](projection.example.json) at
`/code/face/projection.json`, replacing the example identities with installed pins.
`mission_source` is the Slow Loop; `router_source` is the trusted application
router; `speech_source` is the speech adapter. `voice` is `off`, `ptt`, or
`full_duplex`. PTT/capture/duplex selection and native stop/duck remain adapter
configuration, not guest audio processing. Grants and advertised product adapter
operations are required independently; a manifest or source string grants nothing.
Configuration is bounded to 2048 bytes and pinned in state. Replacing/removing it
requires an explicit state migration/reset; it never silently rebinds old reports.

Deliver these messages through the existing authenticated router inbox
(`/data/inbox.jsonl` plus host-owned `runtime.inbox` wake). No subscription to a
new adapter event or change to frozen wire schemas is needed. Trusted local hosts
may also deliver the same source-pinned events directly. Each source's `seq` must
increase across all its messages; inbox and source fences survive guest restart.
The router must select focus before forwarding the mission's first report.

- `face.focus`, from `router_source`: `{mission, intent, audience: "user",
  feature_request?}`. `intent` is a plain user-facing label, not an operation name.
  Only explicitly selected user missions may project. Background/housekeeping
  focus and unmatched mission reports are ignored. Replacement clears prior
  counters; the Face never infers user priority from task wording.
- `intent.report`, from `mission_source`: the actual FSF-3
  `{mission, intent, status, progress: {done, total, unit, phase}, question?}`.
  Status is `working | done | failed | needs_help`. The producer's internal
  `intent` is never rendered; the selected user label is used instead. Counters
  are copied, not estimated; invalid `done > total` is ignored. Unknown totals
  display `— · 0/0`, not fabricated completion.
- `feature.update`, from `router_source`: `{to, request, state, summary}` with
  `state: received | building | shipped | failed` and `to` equal to this Face.
  This implements the design's application-local projection contract, not a
  new Factory producer or frozen protocol. Only a matching `feature_request`
  speaks/chats; other engineering work affects the Factory status only.

### Outputs and thin-client mapping

All outputs use the existing granted Action envelope. `face.hud`, `face.chat`
and `face.deck` are application-local product adapter operations, not new
normative Coglet capabilities. A deployment must advertise/grant and map them:

- `face.hud {text}` → ActionBar/HUD replacement: one normalized intent line such
  as `Build a castle (30% · 3/10)`. Empty text clears stale focus counters.
- `face.chat {text}` → in-game chat append. Initial/status changes and follow-up
  questions are concise; progress-only updates do not spam chat or speech.
- `face.deck {strip, inspectors, chat}` → Command Deck status replacement,
  expandable `fast`, `slow`, `factory` inspector models and optional live-chat
  append. `chat: null` means no new message, not clear history. The strip is
  `Fast: ready | Slow: working | Factory: building`, derived from the same
  accepted stream. Fast's label describes routing readiness, not a physical
  body-lease/actuation measurement.
- `speech.speak_chunk` → the existing speech adapter, identical concise text to
  chat, fresh stream, one final chunk. Both voice modes share this path.

`/data/face-projection.json` atomically exposes the latest HUD/Deck snapshot for
inspection with the guest state and staged effects. Thin clients only render;
product-specific Minecraft/Command Deck widgets remain in their product repos.
No raw speech transcript is retained. One bounded latest reply may wait up to
30 seconds for the preceding speech action's terminal outcome; new replies
coalesce rather than collide with an open speaker stream. Native interruption
immediately discards this pending reply. Unsafe tool tokens,
paths/markup and control characters are refused or replaced with natural fallback
questions; whitespace is collapsed and visible labels/replies are bounded.
In projection mode, legacy `face.say` and transcript echo cannot bypass this path.

Required invariant: speech interruption never cancels the active mission.
The native adapter owns stop/duck; `speech.start`/`speech.barge_in` suppress new
projection speech in the same batch and across subsequent wakes until the
matching utterance final, without changing mission state or issuing a body/Slow
Loop cancellation. Suppressed or interrupted replies are never replayed. Existing optional
ADR-0051 speech Work has its own epoch-cancellation contract, unchanged here;
mission projection does not use that publication mapping for in-world jobs.

Acceptance (transactional guest-host integration, not real-device acoustics or
product widget deployment):

```sh
cargo test --locked --manifest-path coglets/face/Cargo.toml --test fsf_surface_projection
```

The named target drives the real Slow Loop guest through receipt-driven `3/10`,
forwards its emitted reports through Face's public inbox entry, and verifies
HUD, inspectors, shared live chat/voice, housekeeping suppression, pinned sources,
restart/replay, rollback and speech-only interruption. The producer continues its
original lease/cursor to `10/10` after barge-in. Existing speech/Work tests must
also pass with `cargo test --locked --manifest-path coglets/face/Cargo.toml`.

## Evidence boundary

The actual Wasm imports restricted WASI file operations. The production runtime
now hosts these transactionally. The named runtime integration test
`persisted_face_wasm_emits_to_compiled_adapter_barges_reopens_and_reexecutes`
executes this guest against real capture events from the compiled Swift adapter,
asserts its emitted speech is rendered then cancelled at 1200 ms, collects the
adapter's owner-only heard read into journaled `runtime.heard` state containing
only the aligned `Hello` prefix, reopens the WAL, and verifies a duplicate old
final cannot emit again. Independent actual-Wasm
re-execution matches every archived output hash. The simulator owner is explicitly
set to this manifest's ID, not changed in the guest.

Run from the repository root after building the Swift executable and this guest:

```sh
cargo run --locked -p coglet-runtime --features native-engine \
  --example qualify_apple_guest -- coglets/face/target/wasm32-wasip1/release/coglet_face.wasm
FACE_MAC_EXECUTABLE="$PWD/surfaces/face-mac/.build/debug/face-mac" \
COGLET_FACE_WASM="$PWD/coglets/face/target/wasm32-wasip1/release/coglet_face.wasm" \
  cargo test --release --locked -p coglet-runtime --features native-engine \
  --test face_mac_adapter -- --ignored
```

Release host execution is intentional: debug WAMR host bookkeeping exhausted the
unchanged one-second guest wall budget. No production deadline was enlarged.
This qualifies injected-media RuntimeService heard projection/replay, **not** actual
C-ABI embedding, native alignment, acoustic measurement or full M2b acceptance. macOS
execution of the new integration must pass in the Swift workflow before claiming
native proof.
