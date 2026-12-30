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

## Heard context on open and reconnect (opt-in)

`{"router": "hub:<64 hex>"}` in `/code/face/attention.json` makes Face keep the
latest `face.attention_summary` `{summary}` inbox message from that router, at
most 2,048 UTF-8 bytes. When a live session is admitted, Face sends it once as
passive `interaction.inject_context`, labeled as untrusted heard context and
cut to fit 2,048 bytes. It does not speak, and it is not authority to execute
or to disclose to a provider. A newer summary waits for the next session.

The deployment needs the interaction session catalog and a grant for
`interaction.inject_context`. While installed, only the adapter and correlation
of a `speech.session_open` can settle it. State written with this file is not
readable by an earlier guest: remove the file and let one wake run before a
rollback. Mocked replay tests this, not a real provider or native voice.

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

### Background asks (ADR-0077, off by default)

`detached_timeout_us` (1 to 600000000) in `/code/face/work.json` opts `ask` into
background work. `remember`, `recall` and browser `do` stay synchronous.

When the router reports the admission as succeeded, Face answers the provider call
once with `{accepted: true, request}` and keeps the binding through later turns
and barge-ins. This needs an admitted realtime session, outside room mode, and one
of four free slots; otherwise the call stays synchronous. Until admission, the
`timeout_us` and turn fences apply as before. The terminal report reaches the
current session through `interaction.inject_context`. Without a session it is
dropped, because Face stores no answer text. `face.work_cancel` `{request}` from
the speech source cancels the request (no shipped surface sends it yet). Expiry
and a configuration change cancel it too.

**Do not rely on more than 30 seconds yet.** The WorkRouter, the runtime clock
mapping and `fast-loop-work` still end execution at the `intent.request`
deadline. Face waits longer, but those parts do not.

The installation also needs the `interaction.inject_context` grant. Before going
back to an older Face, remove `detached_timeout_us` and let Face wake once: an
older version cannot read state that has it.

`tests/tools.rs` covers both unavailable speech paths and all three tools plus
aliases, malformed arguments/envelopes, canonical errors, legacy-state migration,
untrusted report statuses and no revival after the next turn. These tests use a
transactional in-memory guest host; they do not exercise provider injection,
native timing, acoustic behavior, adapter cancellation or an app consumer.

## FSF-4 unified mission projection

The opt-in server-side projector consumes real FSF-3 reports, not frozen ADR-0051
Work results. It neither admits nor cancels world jobs. Baseline behavior remains
unchanged without configuration. Projection inbox messages never enter Work routing.

Install [projection-manifest.json](projection-manifest.json) and the identity pins
from [projection.example.json](projection.example.json) at `/code/face/projection.json`.
Replace sample identities with installed mission/router/speech sources. Voice is
`off`, `ptt` or `full_duplex`; capture mode and native stop/duck belong to the adapter.
Configuration is bounded to 2048 bytes and retained in state; changing/removing it
requires explicit migration/reset. Manifest declarations never replace grants.

Deliver through authenticated `/data/inbox.jsonl` plus host-owned `runtime.inbox`.
Direct trusted-host events use identical source pins. Source sequence and inbox
fences persist. The router must select user focus before forwarding its first report:
- Router `face.focus`: `{mission, intent, audience: "user", feature_request?, request?}`.
  Only explicit user focus may project; background/unmatched reports are ignored.
  Replacement clears old counters; the plain user label replaces internal intent.
- Slow Loop `intent.report`: `{mission, intent, status, progress: {done,total,unit,phase}, question?, concierge_acked?, grounding?}`.
  Status: `working | done | failed | needs_help`. A working report already acknowledged by Fast updates progress silently. Receipt counters are copied;
  `done > total` is ignored, unknown totals show `— · 0/0` without guessed completion.
- Router `face.say {text}` from the authenticated inbox uses the same pinned router and safe prose checks. Projection queues it through the normal chat and speech path.
- Router `feature.update`: `{to,request,state,summary}` addressed to this Face;
  state: `received | building | shipped | failed`. Only the focused feature request
  chats/speaks; background engineering affects Factory status only.

Optional application-only L9 grounding (not ADR-0051 Work or a wire extension):
- Pin `face.focus.request` to a fresh 32-lowercase-hex request ID. Reports for that
  focus must carry the same `grounding.request`; untyped reports cannot replace it.
- `grounding` is `{state: "grounded", request, answer?}` or
  `{state: "missing" | "ambiguous", request, slot}`. A slot is
  `{slot_name, expected_type, required: true, candidates}`. Names contain only ASCII
  letters/underscores (at least one letter), at most 32 bytes; underscores display
  as spaces. Types are `text`, signed 64-bit `integer`, or `boolean`.
- Missing slots require empty candidates; ambiguous slots require 2–8 distinct
  typed candidates. Text values are at most 64 bytes and obey Face's safe-prose
  boundary. Unknown fields, nested values and multiple slots are rejected.
- One slot question per request: Face projects `needs_help` with a generated
  targeted question and explicit candidates, never producer question prose. Resolve
  via the pinned App's grounded report with `answer: {slot_name, value}` matching
  the pending type and offered candidate. Once grounded, opening another slot
  requires a fresh router-selected request. Speech text cannot resolve a slot.
- Grounded reports clear question prose and add no model/clarification calls.
  The user's typed answer goes from the surface straight to the App
  ([ADR-0059](../../docs/adr/0059-grounding-answer-path.md)), as the
  `grounding.answer` event of the
  [`grounding` catalog](catalogs/grounding.catalog.v1.json). The App validates it
  and reports `grounded` with `answer`, then again without it. Face republishes
  the value on `face.deck`, so do not use this path for secrets. No installed
  component yet routes the App's report back to Face.
  Fixed-schema reports omit both focus `request` and report `grounding` to bypass
  this gate. Neither path executes work or grants authority. Request/mission and
  source-sequence fences survive restart; barge-in only affects speech.

Product-local granted actions (not new normative capabilities) map to thin clients:
- `face.hud {text}`: replace HUD with `Build a castle (30% · 3/10)`; empty clears it.
- `face.chat {text}`: append concise status/follow-ups, not progress-only spam.
- `face.deck {strip,inspectors,chat}`: `Fast: ready | Slow: working | Factory: building`,
  expandable fast/slow/factory inspector models and chat append (`null`: no append).
  Fast denotes routing readiness, not measured body custody. Product widgets stay
  in product repos; deployments must advertise/grant/map these operations.
- Existing `speech.speak_chunk`: concise chat text, fresh final stream, both modes.
  Coalesce per wake; one bounded latest reply waits up to 30 seconds for the prior
  terminal outcome/rejection. No synthesis-based completion or automatic retry.

`/data/face-projection.json` is the atomic latest HUD/Deck snapshot. No raw speech
transcript persists. Prose is bounded, single-line, and refuses raw tool/path/markup
leaks with natural fallbacks. Legacy `face.say` and echo cannot bypass projection.
Required invariant: barge-in/start drops pending speech and retains input mute
across wakes until the matching revision-fenced final, without cancelling jobs.
ADR-0051 speech Work retains its separate unchanged epoch-cancellation contract.

Run `cargo test --locked --manifest-path coglets/face/Cargo.toml --test fsf_surface_projection`
and the full Face suite. The public guest test forwards actual Slow Loop receipts
through Face inbox, checks 3/10 HUD, chat/voice, inspectors, housekeeping, replay,
rollback and actual speech reducer admission; the original mission reaches 10/10
after barge-in. This proves guest integration, not device acoustics/widget deployment.

## App routing (opt-in)

Install [apps-manifest.json](apps-manifest.json) and `/code/face/apps.json`:
`{"apps":["browser","notes"],"model":"<route>","llm_sender":"hub:<64 hex>","min_confidence_millionths":800000}`
(2-16 distinct app names, at most 2048 bytes; a malformed file fails closed).
A final utterance then gets no echo. The Face sends one `llm.complete` request
with `input` `{kind: "decide.choice", instructions, state, options}`. The gateway
must answer that kind with `output` `{choice, confidence}`, with `confidence` an
integer in millionths, as an `llm.reply` inbox row from `llm_sender`. An offered
choice at or above the threshold emits the product-local granted action
`face.route {app, source, utterance}`. The transcript is not persisted, so the
consumer joins it by source and utterance. Any other answer, including a failed
reply, asks the user which app and routes nowhere. The user's next utterance is
a new question. A new utterance or barge-in drops the pending one. Room,
projection and admitted provider sessions do not use app routing. Do not combine
`apps.json` with `realtime.json`: an utterance that ends while the provider
session is still opening is served by both.
`tests/app_routing.rs` covers these paths and replay.

## Shared-room policy

Install `/code/face/room.json`, for example
`{"names":["Orbi"],"owner":"Pat_P","bots":["Watson"],"radius":96}`.
Without this file, plain Face echo, realtime admission, and projection reply
filtering retain their existing behavior. Invalid room configuration fails closed.

The router appends canonical JSON lines to `/data/inbox.jsonl`:
`{"event":{"correlation_id":"<32 hex>","kind":"face.presence","logical_time":1000,"payload":{"online":["Pat_P"],"near":[{"name":"Steve","dist":5}]},"seq":1,"source":"hub:<64 hex>"},"id":"<32 hex>","index":0,"sender":"hub:<64 hex>"}`.
Keys must be sorted, indices dense, and lines newline-terminated. A host-authored
`runtime.inbox` event from this Face's identity with `{"index":0}` exposes the
row. `face.say` uses the same envelope with payload `{"text":"hello"}`.
All current presence rows are folded before conversational output. An online
human owner or nearby non-bot wakes Face; snapshots expire after 60 seconds of
logical time. Sleep or an unaddressed last turn suppresses chat/voice, not status
HUD/deck updates. Replies allow only explicit `/msg <player> <message>` commands.

Room mode never opens a realtime provider at `speech.start`: the vocative is not
known yet. The current session API opens live microphone capture and has no
addressed-final transcript replay input, so opening at final is not useful or
safe. Addressed final text uses local echo (or configured router projection),
not provider inference; foreign vocatives and mentions stay silent. Previously
tracked pending/admitted sessions are closed with canonical `{session}` actions
when room mode is enabled, and a late successful admission is closed again.
Old state written before session IDs were retained cannot recover those IDs;
restart the adapter when upgrading an already-running old provider session.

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
