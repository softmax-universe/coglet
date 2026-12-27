# Coglet surface SDK for Swift

SwiftPM library for macOS 14+ and embedded iOS 17+ hosts. It uses the existing
`CogletTypes` strict deterministic-CBOR codec and frozen `spec-v0` contracts;
it contains no Mindister/legacy implementation code or third-party transport.

## Recorded host Choice (opt-in, offline)

`DecisionRouter.routeRecordedChoice(_:question:menu:)` consumes `Result<Data, Error>`
containing the existing host `coglet-llm` `decide::Journal.replay_bytes` result JSON.
It accepts a single named Choice answer and validates the complete distribution
against the caller's `LegalMenu`, then reuses `routeChoice` for exact candidate
selection and confidence routing. Multi-question recordings, missing/extra/duplicate
answers or fields, wrong kinds and malformed probabilities explicitly fall back;
a well-formed low-confidence answer escalates. There is no default candidate.

The host records unsigned integer millionths, not provider floats. This adapter
never normalizes, quantizes, rounds or repairs sums: they must equal 1,000,000
exactly. Byte-distinct Unicode labels remain distinct. Confidence is independent
of selected-label probability; neither implies measured calibration.

Run the offline example and tests from the repository root:

```sh
swift run --package-path sdk/surface-swift RecordedChoiceExample
swift test --package-path sdk/surface-swift --filter RecordedChoiceTests
```

The example consumes a real-format synthetic recorded fixture, not live-provider
evidence. The adapter performs no I/O, callback, retry or effect. Success returns
the original caller-owned candidate only. The caller retains host request/replay
binding, freshness, current legality, grants and ordinary effect checks; input
bytes and menu membership confer no authority. Defaults and existing APIs remain
unchanged.

## Host integration

1. The trusted supervisor configures the runtime identity binding, local OS and
   privacy permissions, supported operations and grants. Select only implemented
   `SurfaceOperation.builtins`; reserved/test names are not production operations.
2. Provision a `FileSurfaceLedger(directory:newIdentity:true)` **once for a NEW
   surface identity**, then reopen with `newIdentity:false`. A missing/corrupt
   ledger is fatal: reconcile uncertain actions and rotate identity, never silently
   make an empty ledger. Each identity has one exclusive supervisor-owned instance.
3. Implement `SurfaceNativeBackend`. `preflight` has no effects; `begin` runs only
   after durable admission. Return nil for asynchronous work and call `complete`
   with the captured action owner, ID and grant epoch only after actual rendering
   or provider completion. Synthesis/queueing is not proof of playback. Stop must
   synchronously fence capture/output/provider callbacks and clear private data.
4. Construct `SurfaceSession` with monotonic microsecond clock and the authenticated
   binding. Before native capture/provider generation, call
   `openNativeObservationSession(owner:epoch:)` and capture its opaque token in
   every callback. `publishObservation` validates the selected payload, current
   owner/resources/epoch and native-session token; transcripts also pass the
   revision/final normalizer. All events share the durable sequence allocator and
   bounded queue with outcomes. Replacing/closing the native session fences its
   old callbacks without needing a grant transfer. Never mint a token on arrival
   of a delayed callback. Close it on provider session close or capture restart.
   `start`, send drained CBOR to the runtime, feed received CBOR to
   `receive`, and call `tick` on the non-audio control queue (at least every 10ms
   while active). `tick` checks health, grants and action deadlines. Native hardware
   timers/off-switches remain independent of a hung control queue.
5. On ANY dispatch/transport failure call `disconnect` and close the transport.
   No grants or effects survive reconnect. Session construction advances the durable
   epoch and fails uncertain admitted actions rather than replaying physical work.
   It commits a running marker before returning any authority. An unclean restart
   (including an old ledger with no marker) latches stopped until local reset, even
   if the last kill save failed. `disconnect` and deinit leave this marker armed.
6. For an orderly shutdown, fence external callbacks and call throwing `close()`.
   It durably marks the ledger clean but **never clears kill**. Both `close()` and
   operator reset retire the instance, even on error; never reuse it. Reopen after
   failure to reconcile. Keep one exclusive supervisor/session per identity and
   an external identity anchor: deleted state is not permission for a new ledger.

All session and transport calls are serialized by the caller on one non-audio
queue; they are intentionally not `Sendable`. A native off-switch FIRST stops I/O
without waiting for that queue, then calls `kill` to persist the latch and notify.
Only the explicit trusted `localOperatorResetForNextConnection` API, after
`disconnect()` (not terminal `close()`), can clear the latch. It does not reopen
this connection or install new grants; construct and negotiate a new session.
Never expose it as a coglet/provider/hub operation. iOS suspension follows the same
stop/revoke path; no background-execution promise is made.

### Original native browser speech ingress (trusted local API)

`NativeBrowserSpeechIngressOwner` composes the real `SurfaceSession` allocator,
metadata-only association and settlement with a required
`NativeBrowserOriginalControlChannel`. Create it with the observation token
captured at original provider generation startup, never inside a late callback.
`admitOriginalCall(turn:)` takes no arguments/result bytes: it drains SDK frames,
requires recipient source-position acknowledgement **before** burning a slot,
checks that injected callbacks did not move that position, then admits only via
the original native owner and checks exact post-WAL source/grant/sequence/time/
correlation/turn/call/owner/work-epoch/name metadata. No duplicate work event or
provider send is emitted. `reconcileTerminal()` reads only that same original
channel's known terminal metadata; nil is not success. Duplicate/foreign terminal
metadata is fatal. A channel is claimable by one owner only, without reconnect.

The channel constructor requires all four boundary closures; there is no default
or send-only success implementation. They must retain the actual authenticated
original runtime/provider incarnation. The local opaque incarnation object is a
custody identity, **not authentication or a grant**. Barrier replies must come
from actual recipient consumption of *all* preceding frames, including any frames
previously drained outside the owner. Admission metadata must come directly from
`InstalledBrowserProvider::admit_original_call`'s post-WAL
`NativeBrowserSpeechWork`, not by echoing the reservation. The terminal closure
must read retained native terminal custody, not infer it from a write or timeout.

On any uncertainty, `invalidate()` synchronously invokes the channel's original
runtime/provider publication fence before disconnecting Session. Session also
invokes that fence before native backend teardown, speech-work epoch fences and
barge publication; its inner `guarded` failure cannot disconnect before the
original fence. Fence closures must synchronously stop native publication, may
not reenter Session, queue a Task or drain/replay TLS. The host MUST still invoke
`invalidate()` before lifecycle changes outside Session, including binding or
capture replacement and external toolbar Stop. Owner abandonment fences and
disconnects too. All calls remain serialized on one
non-audio control owner, with finite channel waits and no held effect permit.

### Opt-in Rust original-control peer

Required invariant: the control peer owns the actual original authenticated TLS
provider and exact runtime speech session. `NativeBrowserOriginalControlPeer`
(Rust, `browser-provider-native`) consumes those owners before the first source
event. Its one-shot `handoff()` transfers a version-1 native function table and
context to `NativeBrowserRustControlPeer` (Swift). The trusted embedding host
keeps the originating runtime image and Rust host owner alive. These pointers
are in-process capabilities, never serialized or passed to a helper process;
there is no listener, dynamic-symbol fallback, identity-string constructor or
Foundation writer adoption. This is an optional embedding, not an added frozen
Surface C ABI or RuntimeMCPControl opcode.

Suggested mechanism: perform SDK negotiation with `peer.consume(s.drain(),
session: s)`, deliver the returned runtime control replies to that same Session,
and use `peer.makeChannel(session:)` for `NativeBrowserSpeechIngressOwner`.
Previously drained frames must also go through `consume` on this same serialized
non-audio owner. Rust enforces contiguous source consumption (including frames
before the barrier), exact epoch/next-position agreement and one-shot admission;
backpressure/uncertainty burns the peer instead of acknowledging a send. Original
provider call selection and arguments stay inside the TLS receiver. Closed,
bounded JSON only carries native control metadata and hex Surface frames, never
provider call IDs, browser arguments, result bytes or a caller terminal flag.

The Rust host uses `drive` for finite original provider/binding/publication
progress, never across an await or a callback into Swift. Only a completed
`InstalledBrowserPublication::into_terminal_receipt()` can return a consumable
terminal to `drive`; reserved/partial/unknown publication cannot mint that token.
Store and DeviceHandler checks remain mandatory at every actual writer poll.
The C fence shuts down the original provider and disconnects the runtime speech
session synchronously before returning; either host drop or Swift release also
fences. No reconnect, TLS flush or autonomous queued write is introduced.

`python3 sdk/surface-swift/check-native-control.py` builds a Swift fixture loaded
into the actual signed Rust/TLS test process. It exercises real SDK negotiation,
consumption of previously drained `speech.start`, original post-WAL admission,
nonterminal refusal and synchronous invalidation; separate native controls reject
missing/gapped/foreign barriers, duplicate admission and forged provider fields.
Compiled completion cases exercise native receipt retention and exactly-once Swift
settlement, plus denial before write and partial-write revocation. Those component
cases explicitly supply local assignment/browser/report ingress and a test Store
callback, not installed WorkRouter qualification; the actual installed Store gate
is covered separately by `browser_installed_owner`. The earlier closure-only tests
remain local recipient fixtures, not Rust WAL.

Missing integration remains explicit: helper-process startup supervision,
process-loss/durable lifecycle joining, enrolled S4a actuation and full L4
qualification are separate work. Local test TLS is not live-provider acceptance.
RuntimeHost's default refusal stays closed. No grants, enrollment, credentials,
activation defaults or frozen Surface/provider wire shapes change.

### AF_UNIX

`SurfaceSocketListener(directory:runtimeUID:)` creates a NEW 0700 directory and
0600 socket. It refuses existing paths instead of deleting a service's socket.
`acceptConnection` authenticates OS peer UID (`getpeereid` on Darwin,
`SO_PEERCRED` on Linux), before any hello is trusted. Same-UID hostile processes
are outside this boundary; use product sandboxing if needed. Do not expose it on
a network. The accepted transport owns its fd on successful construction only.

`enqueue`, `flush` and `receive` are nonblocking. Flush tracks partial writes;
write success is not action acceptance. Incremental framing handles arbitrary
fragmentation/coalescing, validates 1 MiB lengths before payload allocation, and
rejects truncated EOF/profile/schema/direction errors before dispatch. Queue
capacity is 128 control messages; overflow closes rather than dropping outcomes.

### Embedded ABI v1

Supply `SurfaceRuntimeABI(open:send:recv:close:)` from the linked runtime's exact
`coglet_surface_*` symbols. The SDK does not dynamically load code or provide a
runtime substitute. The configured application/runtime binding precedes open.
`EmbeddedSurfaceTransport.send` returns false for would-block (no copy/effect;
retry identical bytes). Receive performs NULL/0 size query, then an exact read;
no caller buffer or pointer is retained. Close is idempotent and applies the
runtime's disconnect path. The legacy initializer continues to use the legacy
runtime slot; it does not select or switch explicit instances.

For multiple embedded owners, supply `SurfaceRuntimeInstanceABI` from the same
linked runtime image. It uses the existing opaque-instance API in
`crates/coglet-runtime/include/coglet_runtime.h`; no new ABI, dynamic loading or
process-global selector is added. For example, in an application that imports
that C header (or equivalent exact C declarations):

```swift
let instanceABI = SurfaceRuntimeInstanceABI(
    create: coglet_runtime_instance_create, start: coglet_runtime_instance_start,
    status: coglet_runtime_instance_status, stop: coglet_runtime_instance_stop,
    destroy: coglet_runtime_instance_destroy, open: coglet_surface_open_instance,
    send: coglet_surface_send, recv: coglet_surface_recv, close: coglet_surface_close)
let owner = try EmbeddedRuntimeInstance(abi: instanceABI, bindingJSON: trustedBindingJSON)
try owner.start(configurationJSON: trustedStartupJSON)
let transport = try EmbeddedSurfaceTransport(instance: owner, contractProfile: .surface02)
// Use SurfaceSession start/drain/receive/tick as above. Negotiation still gates 0.2.
// On shutdown, first fence native callbacks and disconnect Session, then:
transport.close()
if try owner.stop() { _ = try owner.destroy() }
```

Create a distinct owner and trusted immutable binding for each runtime. These
configuration bytes confer no consent, grants or provider authority. All owner
and link calls must share one serialized non-audio control queue. The transport
retains its owner while its link is live, and closes the native link before
releasing that reference. `stop()` / `destroy()` return false on native status 1
(busy), retaining ownership; close every link for that owner and retry. A true
`destroy()` consumes the handle; start/status/open then throw closed. Explicit
shutdown is recommended; abandonment closes links before the final owner's
deinit destroys the instance. Keep the linked runtime image alive throughout.
Send/receive/close remain link-scoped with unchanged version and backpressure
validation, including cleanup of any link returned by a failed open.

`swift test --package-path sdk/surface-swift --filter TransportTests` runs ordinary
transport fixtures. `python3 sdk/surface-swift/check-native-instances.py` additionally
builds `native-engine,ffi-test-hooks`, links the actual runtime exports into the
Swift tests, enables the four `InstanceTransportTests`, and runs Rust's existing
`native embedded_instances` tests. The supplied `no-effects` conformance fixture
and fresh temporary WALs are the only runtime inputs. This proves native instance
composition/lifecycle and Rust guest isolation, not physical audio or provider
acceptance. The opt-in tests are absent from ordinary unlinked package runs.

## Durability and bounds

The file store fsyncs a private temporary file, atomically renames, then fsyncs
the parent directory before releasing receipts. Exact (coglet,id) retries precede
current epoch/deadline admission and return retained receipts with fresh event
sequence numbers, never repeat effects. A changed full envelope conflicts.
A finished or rejected record is kept for at least 24h after the later of its end
time and deadline; a pending one is kept. Records are dropped only when a session
opens or receives an action, and a record's window starts at the first such moment
after it finishes. 1024 recorded IDs / 256 MiB bound the store. At capacity the link fails
closed rather than issuing an unrecorded rejection.

The window is measured on the host's clock, which may start again at zero after a
restart: a record stamped later than the current time ages from the current time.
That is safe for a clock that restarts at zero; one that jumps ahead of real
time across a restart would drop records early. A host whose clock restarts more
often than every 24h (for example one that counts from process start) may keep
its records and still fill the ledger. A record written by an earlier version has
no stamp and ages from its first load. Each stamp is stored in two optional keys
that earlier versions ignore. Callers must not retry an ID after its window;
`retainedAdmittedActions()` no longer lists dropped actions.
This is an initial bounded store, not a high-throughput production database or exactly-once physical-effects claim.

`SpeechObservations` provides UTF-8-byte-bounded transcript revision/final
filtering and owner/epoch-bound append-only alignment spans. Heard text includes
ONLY spans ending at/before actual played time; unknown alignment gives empty
text and stopped items never advance. A native backend must bind these records to
its real captured session/response IDs, revoke them on ownership loss, and expose
`speech.heard` only when that integration is present. The helper's unit tests do
not prove real acoustic alignment or provider cancellation. Product adapters own
VAD, AEC, STT/TTS, stream ordering, provider sessions and independent timers; do not
advertise optional work/history/session operations without those implementations.

## Legal-menu choice and confidence routing (optional local utility)

`Decision.swift` provides value-only helpers for the typed-decisions SDK pattern
(`docs/ideas/typed-decisions-system-one.md`). It is **not** a wire capability, provider
integration, guest SDK or `decide.ask` client and adds no public wire type. It does no I/O,
retries, credential access or action execution. The caller still owns legality, grants and
every effect; selecting a candidate only returns the caller-owned value and never calls it.

- `LegalMenu` holds 2...255 `DecisionCandidate(label:value:)` entries built only from actions
  that are legal now. Labels are non-empty, at most 1024 UTF-8 bytes and unique byte-for-byte,
  matching the Rust host `decide` conventions. Anything else throws `DecisionError`.
- `DecisionRouter(thresholdMillionths:)` takes an integer threshold in 0...1_000_000 millionths
  (no floating point); keep it in caller configuration. Confidence `>=` threshold acts.
- `route(_:menu:)` returns `.act(candidate)` only for an offered label with valid, sufficient
  confidence. A backend error, wrong answer kind, out-of-range number or label not on the menu is
  `.fallback(reason)` (use your scripted baseline); low confidence is `.escalate(.lowConfidence)`
  (LLM coglet, ticket, attention request, user). Nothing is retried.
- `routeNoul(_:)` uses certainty `max(P(true), P(false))` but reports the verdict separately: a
  confident false is `.confident(verdict: false)`, and only `isApproval` (confident true) approves.

```swift
let menu = try LegalMenu([
    DecisionCandidate(label: "hold the wall", value: Move.defend),
    DecisionCandidate(label: "fall back to the keep", value: Move.retreat),
])
let router = try DecisionRouter(thresholdMillionths: 750_000)
// `answer` is a caller-supplied (e.g. journal-recorded) result, never fetched here.
let answer: Result<DecisionAnswer, any Error> =
    .success(.choice(label: "fall back to the keep", confidenceMillionths: 820_000))
switch router.route(answer, menu: menu) {
case .act(let candidate): perform(candidate.value)   // the caller executes, after its own checks
case .fallback: perform(scriptedBaseline)
case .escalate: askSlowPath()
}
```

`DecisionTests.testRecordedAnswerExample` runs this flow end to end locally.

## Optional local planning prompts

`PlanningPrompt` is an opt-in local helper that builds the gateway's existing
two-string `{system, user}` input (`coglet-llm` `request_body`: exactly those
keys, both strings). It ports the stable-prefix layout from
[think scheduling and prefix cache](../../docs/ideas/think-scheduling-and-prefix-cache.md)
(#381) already implemented for Rust in `sdk/fast-loop`. It does no I/O, does
not talk to a provider, does not grant verbs, adds no wire fields, and makes
no cache-hit or authority claims. Callers still bound inputs and validate
parsed replies against the current kit.

System JSON uses fixed field order: standing identity, instructions, ordered
kit, fixed reply schema. Kit order is preserved, never sorted. Nested object
keys are UTF-8 pairs sorted by UTF-8 bytes (Swift `Dictionary` is not used,
because it would collapse canonically equivalent Unicode keys). Quotes,
backslashes and ASCII controls use JSON escapes; other UTF-8, including `é`,
is emitted raw. User JSON is observations, events, goals and the running
program — the volatile tail. Changing only the tail leaves the system bytes
identical.

```swift
let prompt = PlanningPrompt(
    identity: "planner é",
    instructions: "Use the kit. Return only the fixed reply schema.",
    kit: ["walk", "look"],
    replySchema: .object([
        ("type", .string("object")),
        ("required", .array([.string("steps")])),
    ]),
    observations: .object([("tick", .integer(1))]),
    events: .array([.integer(1)]),
    goals: .array([.string("goal 1")]),
    program: .object([("cursor", .integer(1))])
)
let input = prompt.gatewayInput() // keys: "system", "user"
```

`PlanningPromptTests` (`testVolatileTailPreservesExactSystemBytes`,
`testKitOrderAndSchemaChangesAlterSystem`,
`testUTF8EscapingAndNestedSchemaHaveDeterministicBytes`,
`testBuilderReturnsExactlySystemAndUserStrings`) shares the same literal
expected strings as the Go tests.

```sh
swift test --package-path sdk/surface-swift --filter PlanningPromptTests
```

## Supplied-count tool overhead (optional local utility)

`ToolOverhead.report` accounts for caller-owned complete request catalogs and
invocations over a logical start-inclusive/end-exclusive window. It validates
all supplied records, including those outside the selected window, before returning
any report. Request and invocation IDs are globally unique; tool IDs are unique
within each catalog and keep one schema count across the entire history.
Identities use 1...128 ASCII letters, digits, `_`, `.`, `:` or `-`.

```swift
let overhead = try ToolOverhead.report(
    scopeID: "session:1", tokenCountBasis: "caller-counts:v1",
    requests: [ToolOverhead.Request(
        id: "request:1", time: 10, catalogComplete: true, invocationsComplete: true,
        tools: [ToolOverhead.Tool(id: "search:v1", schemaTokens: 12)],
        invocations: [])],
    window: ToolOverhead.Window(startInclusive: 10, endExclusive: 20))
assert(overhead.totals.unusedSuppliedSchemaTokens == 12)
assert(overhead.measuredProviderSavings == nil)
```

This example is executable in `ToolOverheadTests.testToolOverheadUsageExample`.
Counts are caller-supplied, not tokenizer/provider measurements; actual savings
remain unknown. No input digest or trace provenance is invented. This utility does
not defer tools, prune grants, read history, modify a ledger or call a provider.
Repeated calls count separately; a later invocation does not erase earlier unused
exposure. Rows sort by tool ID, and all totals use checked Int64 arithmetic.

Fixed public limits are 10,000 requests, 128 tools and 256 invocations per request,
10,000 distinct tools, schema counts in 0...1,000,000,000 and logical times in
0...9,007,199,254,740,991. Input must contain at least one request; a valid window
may select none. Temporary accounting state is bounded; caller input allocations
remain the caller's responsibility. Refusal throws without partial results or
retained state. Replay of the same supplied values produces the same report.

## History-driven tool/skill deferral (optional local utility)

`ToolDeferral.project` reuses the revision-pinned `ToolCatalogProjector`. Zero-use
tools and skills over a caller-owned complete `[start, end)` window become
names-only stubs; requested IDs load the original snapshot bytes. The returned
ledger reports per-ID supplied-count overhead saved for a caller-owned
trace/spend record. Recording is explicit and external: this API never writes
`SurfaceLedgerStore`, invents provider savings, changes grants, or mutates the
catalog.

```swift
let result = try ToolDeferral.project(
    catalog: catalog, revision: 7, window: window, history: history)
assert(result.ledger.tools.contains { $0.toolID == "read:v1" && $0.deferred })
let loaded = try ToolDeferral.load(catalog: catalog, revision: 7, requestedIDs: ["read:v1"])
```

This example is executable in `ToolDeferralTests`. Counts are caller-supplied;
`measuredProviderSavings` is always nil. Missing or incomplete history keeps
every schema full. Replay of the same snapshot, window and history yields the
same projection and ledger and leaves catalog bytes unchanged.

## Caller-owned attention context

`AttentionContext` is a pure local value, separate from `SurfaceSession`. The
caller supplies logical microseconds, fragments (including separators) and exact
token charges. It has no tokenizer, clock, provider, scheduler or memory adapter.
Prompt bytes concatenate system, presence, oldest-to-newest notes, then recent
events. UTF-8 byte, supplied-token, event-count and inclusive TTL limits bound the
recent sliding window. Refusals throw without changing any state, including time.

```swift
var context = try AttentionContext(
    limits: .init(recentMicroseconds: 24_000_000, recentBytes: 512,
                  recentTokens: 512, recentMax: 24, notesMax: 3,
                  noteBytes: 64, noteTokens: 64),
    system: .init("SYSTEM\n", tokens: 7),
    presence: .init("PRESENCE\n", tokens: 9))
try context.apply(at: 1, .event(.init("old\n", tokens: 4), completed: true))
if case let .summarize(snapshot) = try context.apply(at: 2, .begin) {
    try context.apply(at: 3, .event(.init("later\n", tokens: 6), completed: true))
    try context.apply(at: 4, .note(generation: snapshot.generation,
                                  fragment: .init("NOTE 1\n", tokens: 7)))
}
let prompt = context.prompt // SYSTEM + PRESENCE + NOTE 1 + later
```

A begin captures only the completed prefix; note completion removes only that
captured range, never newer events. When notes are full, `eviction` exposes the
oldest note and one bounded pending replacement. Persist `eviction.oldest` using
your own storage. Only after durable success supply
`.acknowledge(evictedGeneration:replacementGeneration:)` with that exact pair.
Failure, timeout or queued work must withhold acknowledgment: the oldest stays in
the prompt, the pending replacement is retained, and further begins refuse while
bounded recent events continue. Raw events dropped by TTL/capacity must already
be retained in the caller's journal; this value is not long-term storage.

`AttentionContextTests.testRolloverRequiresAcknowledgment` is executable caller
usage including the exact acknowledgment pair. `testTwoHourReplayBoundedPrompts`
freezes all supplied inputs (including acknowledgments) and reproduces every
output and final state. `Fixtures/attention-vectors.json` is consumed by both
Swift and Rust tests for shared transitions and exact prompt bytes. Swift refusals
are deliberately stricter than the Rust reference's ignored/stale outputs: they
never commit time advancement. No provider/native UI/full-router acceptance is
claimed by these local tests.

## Reference and verification

```sh
swift test --package-path sdk/surface-swift
swift build --package-path sdk/surface-swift
conformance/run --registry sdk/surface-swift/conformance.toml \
  --junit target/swift-surface.xml
```

`coglet-swift-reference` is a test-only stdio/u32be adapter around the SAME session
and codec; it reads the trusted adapter config, not conformance expected responses.
Its backend implements an explicit semantic expression renderer and speech config
snapshot. Optional media routes fail unavailable; unknown streams fail not_found.
It does not claim hardware/provider speech success. Its fixture-only binding must
never be used in a product. The two runtime-under-test scripts are reported as
role skips; all nine surface-under-test scripts execute. `swift.yml` runs this
harness and Swift unit/native buffer/real socket tests on the self-hosted
`coglet-mac` minis, uploading JUnit. The existing generated-code fixture tests
remain in conformance CI.

The reference emits the harness-only stderr line `COGLET_CONFORMANCE_READY`
AFTER durable ledger/session initialization and flushing the initial wire frames.
The registry waits for this exact line with a separate bounded 5000ms connection
budget. No surface-protocol frame or step deadline changes; step zero still has
its 200ms response budget, and the whole-case watchdog still includes startup.
The loader, fixture decoding and initial file/directory fsyncs no longer spend
that response budget. A missing signal or failed initialization fails closed.

`python3 sdk/surface-swift/test_readiness.py -v` delays launch of the real binary
400ms: the registry handshake must pass, and disabling only readiness must
reproduce the step-zero timeout. `python3 sdk/surface-swift/repeat_registry.py`
runs 20 consecutive full registries under two owned CPU burners, recording every
JUnit result, runner/head identity and measured child CPU time in
`target/swift-readiness/`. Both run in the nonrequired `surface-readiness` workflow;
repetition is deliberately absent from required checks.

### Offline SkillCapsule trials

`SkillCapsule` compiles a caller-supplied successful annotated FactoryRuntime
archive into a local deterministic replay. The archive has `sourceSkill`
(`sha256:<64 lowercase hex>`), `parameters` (named string/boolean/safe-integer
slots), `bindings`, `steps`, and `residual`. Each step has a `region` with `op`,
`args`, `pre`, `post`, and `writes`, plus `recorded: {args,before,after}` snapshots.
Expressions have exactly one tag: `param`, `state` (path array), `literal` (any
JSON), or `record` (named expressions). Guards are `{path,equals}` and writes
are `{path,value}`. Residual is `{op:"llm.complete",instructions:"..."}`.

```swift
import Foundation
import CogletSurface

// archivedTrace: Data from your retained successful annotated recording.
let capsule = try SkillCapsule.compile(recorded: archivedTrace)
let result = try capsule.replay(
    params: Data(#"{"item":"birch"}"#.utf8),
    initialState: Data(#"{"available":"birch","selected":null,"staged":null,"ready":true}"#.utf8))
print(result.status, result.actions.count)
// result.state and each action.args are independent canonical JSON Data.
// result.residual, if present, is handoff data for the caller to inspect.
```

The complete executable archive/example is `testPublicOfflineUsage` in
[SkillCapsuleTests.swift](Tests/CogletSurfaceTests/SkillCapsuleTests.swift).
Replay commits each region atomically; every write RHS and action argument reads
that region's entry snapshot. A failed guard or expanded value preserves the
entry state and produces only residual data, retaining earlier successful actions.
No operation or model request is dispatched. Digests identify canonical JSON
content, not signatures, authenticity, grants, or installation authority.

Inputs and expanded JSON values are limited to 65536 bytes, JSON depth to 128,
expression depth to 16, paths to 16 components, parameters to 32, regions to
2...64, and each pre/post/write list to 1...32. Instructions must be nonblank and
at most 4000 UTF-16 units. Unknown fields, unused slots, duplicate decoded keys,
invalid UTF-8/surrogates, and ungrounded or discontinuous recordings throw.
Unicode keys and string values retain byte identity; canonical hashes sort keys
by UTF-16 and use Node JSON number spelling. Integer parameters must be exact
safe integers in the source token, including decimal/exponent forms; tokens that
would round from a fractional or unsafe integer value are refused. Booleans and
numbers remain distinct. This API adds no wire format or admission mechanism.
