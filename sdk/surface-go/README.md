# Go surface SDK

The `surface` package implements the surface-side protocol on the existing
`types` and `codec` packages. The production AF_UNIX transport currently targets
**Linux** (SO_PEERCRED); the protocol core and generated types are independent of
that transport. This is not hub enrollment: the trusted supervisor binds the
surface identity and allowed coglets, then OS peer credentials authenticate the
local runtime before the surface initiates hello.

## Optional read-only watch expressions

`EvaluateWatchExpr` evaluates the existing Rust watch-expression JSON AST against
supplied current/previous snapshots and explicitly trusted kernels, with fixed
input, depth, node, output and operation bounds. It has no host or runtime
attachment. See [watch expressions](WATCH_EXPRESSIONS.md) for the API, semantics,
limits, and executable usage (`go test -run ExampleEvaluateWatchExpr .`).

## Optional caller-owned reader perspective

`RenderReaderPerspective(text, reader, []ReaderPerspectiveName)` renders explicit
`{id}` references using only supplied text and reader-local name pairs. Self
becomes `You` at the start of rendered output or after exactly `. `, `! `, `? `;
otherwise `you`. Supplied names are opaque, unknown IDs lose only their braces,
and unescaped double-quoted spans remain literal. Quotes are escaped by odd
backslash runs; backslashes do not escape braces. IDs match exact UTF-8 bytes,
without normalization or case folding. Duplicate binding IDs refuse, even with
identical names; pass a slice rather than collapsing names into a map.

All strings must be valid UTF-8. Inclusive limits match the Swift renderer:
128-byte nonempty IDs, 256-byte names (empty allowed), 256 bindings, 16384 input
bytes and 65536 output bytes. Refusals return an error and an empty string, never
truncation or partial output. This opt-in pure utility does no recall, identity
lookup, visibility/authorization checks, persistence, or automatic prompt
injection. The caller owns those decisions and destination-specific escaping;
rendered output is not sanitized or an authority claim.

Run the public executable example: `go test -run '^ExampleRenderReaderPerspective$' -v .`.
The broader [memory recall idea](../../docs/ideas/memory-recall-and-forgetting.md)
remains open; this renderer is only its local point-of-view utility phase.

## Optional local last-seen observations

`LastSeenTable` is a zero-value-ready, caller-owned observation table, not an
access authority or a ranking store. `Look(reader, thing, state, logicalMS)`
accepts recorded logical time, shared and nondecreasing across readers. Initial
and unchanged observations emit nothing; a change emits one `LastSeenDiff`.
A nil state reports disappearance once and frees the row; reappearance is a
fresh silent baseline. Empty present state is distinct from absence.

IDs are nonempty UTF-8 without control characters, up to 128 bytes. State is
UTF-8 up to 2048 bytes. The 4096-row limit is global across readers. All refusals
leave rows and time unchanged. Callers serialize access; the utility performs no
IO, persistence, permission checks, or adapter/provider calls. `Render` uses
literal text (including `gone`); escape it for the chosen output context.

Run the complete executable usage example, including error handling:

```sh
go test -run '^ExampleLastSeenTable$' -v .
```

For atomic caller-recorded streams, `ObserveBatch` accepts at most 256 explicit
`LastSeenObservation` values. Each carries `Reader`, `Thing`, `State` (nil means
absent), and `NowMS`. It stages a bounded table copy and commits only after all
observations and output limits pass; every refusal returns nil output and leaves
rows and logical time unchanged. `Look` is unchanged.

Pairs `(Reader, Thing)` must be unique within a batch; distinct readers may
observe the same thing. Changes return `LastSeenReaderDiff` values in input order,
including the emitting reader even when other observations are silent. Omission
never implies absence. Times are globally nondecreasing (equal allowed), and an
empty batch does not advance time. Capacity is checked in input order, so an
explicit disappearance can free a row for a later observation in that batch.

Pass `DefaultLastSeenOutputLimits()` for the hard maxima, or tighter inclusive
`LastSeenOutputLimits{Diffs: n, TextBytes: bytes}`. Zero allows only silent
results; negative or above-maximum limits are refused. Text bytes sum reader,
thing, previous state, and present new state, not rendering/escaping overhead.
The hard byte maximum is `256 * (2*128 + 2*2048)` (1,114,112 bytes). Output values
are detached; callers still serialize access and escape rendered text.

Run the batch usage and acceptance checks:

```sh
go test ./... -run LastSeen -count=1
go test -run '^ExampleLastSeenTable_ObserveBatch$' -v .
```

## Optional local decision utilities

`DecisionMenu[T]` binds caller-owned values to 2..255 distinct, nonempty UTF-8
labels (at most 1024 bytes each), matching the existing host choice convention.
Singleton and empty menus are rejected rather than inventing a second option.
`Select` accepts a caller-supplied recorded/decoded `ChoiceAnswer` and backend
error; it never calls a backend. These are local utility types, not wire types,
a guest SDK, a `decide.ask` capability, or provider qualification.

```go
// Complete candidates already passed the caller's legality checks.
left, wait := &Move{Name: "left"}, &Move{Name: "wait"}
menu, err := surface.NewDecisionMenu([]surface.Candidate[*Move]{
    {Label: "left", Value: left}, {Label: "wait", Value: wait},
})
if err != nil { return err }
// Supply a recording locally; no network, credentials or action invocation.
recorded := &surface.ChoiceAnswer{
    Choice: "left",
    Probabilities: map[string]surface.Millionths{"left": 950_000, "wait": 50_000},
    Confidence: 950_000,
}
selection := menu.Select(recorded, nil, 900_000)
if candidate, ok := selection.Candidate(); ok {
    // candidate == left. Recheck current legality/grants before any execution.
    fmt.Println(candidate.Name)
} else {
    // Explicitly choose your scripted fallback or escalation here.
    fmt.Println("escalate:", selection.Reason())
}
```

The standalone executable Go example `ExampleDecisionMenu_Select` in
`decision_test.go` defines its candidate type and runs without a provider:

```sh
go test -run '^ExampleDecisionMenu_Select$' -v .
```

All probabilities, confidence and thresholds are integer `Millionths` in
0..1_000_000, inclusive. Threshold equality selects; the full distribution must
cover exactly the offered labels and sum to 1_000_000. Confidence is independent
of that distribution and is backend-reported, not measured calibration.
Unoffered labels, nil/malformed answers, invalid bounds, backend errors and low
confidence expose no candidate, only an explicit `DecisionReason`. `Candidate`
returns `(zero, false)` for fallback (including the zero `Selection`); always
check the bool, since a legitimate selected candidate may itself be nil/zero.

`RouteNoul(&probabilityOfTruth, backendErr, threshold)` uses host certainty
`max(P(true), P(false))` but returns distinct `NoulTrue`, `NoulFalse`, or
`NoulEscalate` values. Confident false is not approval; an exact 500_000 tie
always escalates. Invalid/missing inputs, errors and low certainty also escalate.

Menus snapshot label/value bindings; `Labels` returns a fresh copy. Generic
values are shallow-copied, so use pointers to preserve candidate identity and
synchronize mutable pointees. Do not mutate an answer/map during selection.
These pure helpers do not check grants or ongoing legality, execute native
callbacks/actions, retry, fetch recordings, or perform IO. The caller retains
all those responsibilities and explicitly decides what fallback means.

### Recorded host Choice adapter

`menu.SelectRecordedChoice(recordedBytes, "move", backendErr, threshold)` consumes
an existing `coglet-llm` `decide::Journal::replay_bytes` result, without hand-mapping
its answer. This opt-in adapter supports a request with exactly one Choice question;
extra, missing or duplicate answers are refused, not partially trusted. The
question name must match the original request and all distribution labels must
match the complete menu. The existing Go utility is named `DecisionMenu` (the
legal-menu pattern), not a separate wire `LegalMenu` protocol.

The host implementation in `crates/coglet-llm/src/decide.rs` is the format owner:
`result_json` records `answers` and `usage`, a `"kind":"choice"` discriminator,
and integer millionths for probabilities/confidence. It does not record provider
0..1 floats. The adapter accepts those already-quantized integers unchanged; it
never normalizes, rounds, or tolerates a sum other than exactly 1_000_000. It
validates the whole single-question result including unsigned usage counters,
refuses unknown/duplicate fields and invalid UTF-8/UTF-16 escapes, then delegates
the exact distribution, threshold and candidate routing to `Select`.

The embedded offline fixture `testdata/recorded_choice.json` uses this real host
format. Run its complete executable usage (including explicit refusal handling):

```sh
go test -run '^ExampleDecisionMenu_SelectRecordedChoice$' -v .
```

Fixtures are tests, not provider or calibration evidence. This adapter does no
I/O, callback, retry or effect; it neither opens a journal nor verifies its
provenance. Callers bind recordings to the original request and retain freshness,
current legality, grants, and final effect checks. A successful selection returns
the original caller-owned candidate; every refusal exposes no candidate, never
the first/default option. Defaults and existing `Select` behavior are unchanged.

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
keys (including Unicode keys) are sorted by UTF-8 bytes so the same map always
emits the same bytes. Quotes, backslashes and ASCII controls use JSON escapes;
other UTF-8, including `é`, is emitted raw; invalid Go string bytes become U+FFFD. User JSON is observations, events,
goals and the running program — the volatile tail. Changing only the tail
leaves the system bytes identical.

```go
p := surface.PlanningPrompt{
    Identity: "planner é", Instructions: "Use the kit. Return only the fixed reply schema.",
    Kit: []string{"walk", "look"},
    ReplySchema: surface.PlanningObject(map[string]surface.PlanningJSON{
        "type": surface.PlanningString("object"),
        "required": surface.PlanningArray(surface.PlanningString("steps")),
    }),
    Observations: surface.PlanningObject(map[string]surface.PlanningJSON{"tick": surface.PlanningInt(1)}),
    Events: surface.PlanningArray(surface.PlanningInt(1)),
    Goals: surface.PlanningArray(surface.PlanningString("goal 1")),
    Program: surface.PlanningObject(map[string]surface.PlanningJSON{"cursor": surface.PlanningInt(1)}),
}
in := p.GatewayInput() // keys: "system", "user"
_ = in
```

```sh
go test . -run '^TestPlanningPrompt'
```

## Host integration

```go
// stateDir already exists, is owned by this user, and has mode 0700.
// Provision Create:true ONCE for a new identity; never recreate a lost ledger
// for an enrolled identity. Keep the supervisor identity anchor externally.
s, err := surface.New(surface.Config{
    Identity: surfaceKey, Coglets: enrolledCoglets,
    Ledger: filepath.Join(stateDir, "receipts"), Create: firstProvisioning,
    Stop: device.StopAll, // synchronous, bounded, independent of control/storage
})
if err != nil { return err }
defer s.Close()

op, err := surface.BoundOperation("expression.set_expression",
    device.PrepareExpression, device.ApplyExpression)
if err != nil { return err }
if err = s.Register(op); err != nil { return err }

// Alternatively use ListenUnix(...).Accept() when the surface owns the socket.
conn, err := surface.DialUnix(runtimeSocket, runtimeUID, runtimePID)
if err != nil { return err }
defer conn.Close()
return surface.ServeUnix(ctx, s, conn, surface.ServeOptions{
    Configured: func() error { return s.Grant(effectiveGrants) },
})
```

Register only operations the device actually implements. `BoundOperation` selects
its release-pinned schema binding and minimum resources; `Register` rejects
unknown/reserved names and missing resources. `bindings.json` is a byte-identical
copy of the spec catalog, enforced by `TestCatalogMatchesSpecAndSemanticByteBounds`.
No schema URI is fetched. Grants use generated `types.Grant`; all incoming and
outgoing envelopes and operation args/results use generated validation. Generic
maps use the native codec integer model below, never JSON floating-point numbers.

`Prepare` is side-effect-free. `Execute` is a bounded/nonblocking native handoff,
already under the effect fence: **do not reenter Surface methods or Context.Effect
from either callback**. Return a result map for synchronous success, or nil for
asynchronous work. An asynchronous backend retains the original RequestContext
and calls `Complete(ctx, status, result, code)` from its completion queue. Its
`ItemID` is the original owner-scoped wire action ID, not a native job token.
Call `ctx.Effect(fn)` around each later native effect; it checks the retained
generation, kill latch, lease expiry and exclusive deadline under the same lock
as StopAll. Capture native session IDs too; never obtain a new Context inside an
old provider callback. `Context(owner)` is for starting unsolicited capture;
`Event(context, operation, payload)` uses its original authority.

Serialize custom `Open/Receive/Drain/Tick` loops on one control owner. Prefer
`ServeUnix`: it bounds both output queues, supports fragmented/coalesced frames,
preserves generation tags through partial writes, purges revoked private replies
and observations, and disconnects on a revoked partially written frame. `Poll`
is for bounded control work only. `Kill(reason)` is callable from another thread:
it physically stops before waiting for control/storage, durably latches, cancels
pending work and sends kill then stopped health. Only a local `Reset` while
disconnected clears the latch. No wire message, reconnect or ready health does.

## Durability and limits

Trusted local `Config.ContractProfile` defaults to `surface-0.1` (including the
Go zero value). Explicit `surface-0.2` adds the narrow app-operation grammar and
offers wire 0.2 with unchanged 0.1 fallback. `NewTrustedCatalog(raw, sha256)`
verifies exact distribution bytes and the separate digest before `Config.TrustedCatalog`
can provision operations. Use `s.BoundOperation` for these local bindings.
The existing ledger retains the exact catalog bytes, digest and normalized
profile; a changed or removed catalog/profile requires an explicitly new ledger.
Entry/resource names remain two-component under both profiles.

Compose independently pinned artifacts before constructing the Surface:

```go
// a and b were each loaded with NewTrustedCatalog(exactBytes, reviewedPin).
combined, err := surface.ComposeTrustedCatalogs(a, b)
if err != nil { return err }
// Pass combined as Config.TrustedCatalog; registration/read/act use both catalogs.
```

`ComposeTrustedCatalogs` accepts 1..16 verified artifacts after flattening composed inputs.
Local IR rule names are artifact-scoped. Duplicate entries, resource declarations,
operations or schema URIs are refused; disjoint artifacts may share a namespace.
A single input keeps its original bytes/pin and can reopen an existing singular
ledger. Multiple inputs retain a canonical namespace/digest-sorted set of exact bytes and
pins; reordered inputs reopen the same ledger. Removing or altering any member,
corrupting retained bytes, or upgrading a singular ledger to a composite identity
is refused before recovery/save. Provision an explicitly new ledger for a changed
identity. These are local provisioning identities, not new wire formats.

Catalog regex rules deliberately admit a portable subset, not Rust's complete
Unicode regex dialect. Explicit classes and ordinary repetitions are supported;
shorthand classes/boundaries, inline flags, lookaround, backreferences,
nested/set-algebra/POSIX classes and possessive repetitions are refused instead
of silently changing their language under Go RE2. The exact counted universal
form `^[\s\S]{min,max}$` is supported. Other RE2 limitations (including general
repeat counts over 1000) fail closed. Frozen generated validators are unchanged.

- Single-owner, owned 0600 ledger and stable side-lock file in an owned 0700,
  nonsymlinked directory. Each checksummed snapshot is fsynced, atomically renamed,
  then the directory is fsynced. Native work starts only after durable admission;
  terminal results are persisted before delivery. Storage failure disconnects.
- Pending work at restart becomes failed/unavailable, never re-executed. A durable
  running marker is installed before hello; an unclean restart stays kill-latched
  until local reset. Missing/corrupt state refuses open. External supervisor
  identity continuity is essential if the whole state directory is lost.
- Exact `(coglet,id)` retries replay stored accept/outcome payloads, including
  historical epochs, with fresh event sequence numbers. Changed envelopes conflict.
  Rejected requests are retained too. Epochs, seq and read snapshot revisions
  persist; reconnect requires fresh negotiation and a higher grant epoch.
- At least 24h retention after the later of terminal time and deadline. At most
  4096 retained requests, 64 pending actions, a 64MiB ledger, 128 messages per
  control queue (126 normal/reserved-terminal slots plus 2 kill-notification
  slots), 1MiB per wire frame and 60s future action deadlines. Capacity
  exhaustion fails closed rather than evicting live receipts. Repeated reads use
  unique correlations (65536 retained per connection). Health is sent every 1s;
  3s inactivity or blocked output disconnects and cancels work.
- Supply a thread-safe Clock in persistent logical microseconds when integrating
  a supervisor epoch. The default anchors monotonic process elapsed time to Unix
  microseconds. If the saved surface clock is ahead of that at open, as after the
  system clock was set back, the default carries on from the saved value plus
  one, so the same identity and ledger stay usable; time that passed while the
  surface was down is then not counted. An injected Clock is never adjusted: one
  below the saved value fails closed, as does any rollback while the surface
  runs. EpochFloor can raise, never lower, the externally retained supervisor
  epoch high-water mark.

## Qualification boundary

The test-only `cmd/conformance` host is a semantic expression renderer and empty
speech device. It consumes supervisor fixture configuration and invokes this
public SDK, not expected case responses. It claims only the surface suite:
**9 applicable cases pass; the 2 runtime-side version cases explicitly skip**.
Required conformance CI builds it before all registry consumers and includes it
in every registered run; required Go CI additionally runs race tests and the same
registry entry with a per-case identity/skip audit.

Fixture clock (ADR-0021): when the harness sets `COGLET_FIXTURE_CLOCK_SOCKET`, the
adapter's surface clock and the 100 ms kill follow only the harness's logical-time
advances, and every frame and advance is acknowledged after its output is written
(`ServeOptions.Control`, test-only). Without it the adapter keeps the monotonic wall
clock, which the real-clock SDK tests still exercise. The registry entry sets
`fixture_clock = true`, so the 200 ms case budgets measure the protocol, not runner load.

Native speech stream/chunk/session ownership, media item tables, normalizers,
heard alignment, provider work/handoff and real audio/display qualification belong
to the device backend. The SDK provides identity, schema/byte caps, resources,
durable receipts, completion/cancellation and immutable generation fencing; it
does **not** synthesize audio, infer heard text, implement a provider, or certify
physical speech from wire fixtures. Do not advertise unimplemented operations.
No embedded runtime C ABI qualification, pod or Baby Bear integration is claimed.

```sh
go test ./...
go test -race ./...
go vet ./...
go build -o ../../target/coglet-go-surface ./cmd/conformance
python3 check_conformance.py --binary ../../target/coglet-go-surface --junit ../../target/go-surface.xml
```

Named lifecycle/socket regressions are in `surface_test.go`, `regressions_test.go`
and `transport_linux_test.go`; `TestSurfaceConformance` builds the Go adapter and
runs every frozen surface case through its own registry entry. Python 3.11+ is
needed for that test; no Python package dependency is required.

## Generated message types


`types` contains generated message structs and record-union interfaces. `codec`
implements the native strict deterministic CBOR profile and shared CDDL IR
validator. No external CBOR dependency is used.

```go
import "github.com/softmax-universe/coglet/sdk/surface-go/types"

offer := types.VersionOffer{Versions: []string{"0.1"}}
raw, err := offer.ToCBOR()
decoded, err := types.DecodeVersionOffer(raw)
```

Check errors on every encode/decode. Generic `types.Encode(rule, value)` /
`types.Decode(rule, raw)` support every CDDL entry rule. Generic integers decode
as `uint64` or negative `int64`; lists and maps are `[]any` / `map[string]any`.
`[]byte` / `[]uint8` and byte arrays are rejected as forbidden byte strings;
use `[]uint64` or `[]any` for arrays of integers. Typed nil pointers encode as
null and are rejected when the selected schema requires a record.
Record-only unions expose numbered structs and `DecodeActionAccept` (for
example) selects a validated branch. Optional struct fields use pointers; nil
means absent. An optional `any` pointer can explicitly represent null.

The codec rejects bytes, floats, tags, invalid UTF-8, non-text/duplicate/unsorted
map keys, non-shortest or indefinite encodings, trailing data, and integers
outside `-2^63..2^64-1`. CBOR nesting is limited to 64 and schema traversal to
128. These are message codecs, not transport or temporal protocol conformance.

The validator consumes additive IR v2: intersections validate every branch,
`default` values are metadata only, tuples backtrack over optional/repeated
entries, and array/map/rest occurrence and map-key constraints apply on both
encode and decode. Open records expose a typed `Rest` map for unclaimed keys.
Generic entry selectors accept `file::rule`; uniquely exported qualified and
unqualified names share a Go type alias, preserving native type identity.

Run `go test -v ./...` from this directory. Tests select generated fixture
families using `codegen/contracts.json`; draft-validated families remain owned
by their protocol suites. Adjacent `.json.format` markers explicitly declare
`semantic-vectors-v1` files and every run reports the skipped count. Unknown
markers and malformed case arrays fail. `semantic: true` cases must pass shape
validation even when protocol semantics mark them invalid. Tests retain minimum
corpus counts (33 valid shapes, 43 shape negatives, 17 wire negatives) and check
byte-identical goldens when supplied. Generate with repository `codegen/run`;
don't hand-edit `types/generated_*.go` (schema helpers and per-domain types).
