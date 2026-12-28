# Python surface SDK

`coglet-surface` is a Python 3.11+ uv package. It builds on the generated
`coglet_surface.generated` records and their strict deterministic CBOR codec.
It implements the **surface** side of `spec/surface-protocol.md` 0.1 and explicit
ADR-0030 surface-0.2 provisioning; it is not a
runtime, hub, speech provider or native embedded-runtime C ABI implementation.

```sh
cd sdk/surface-python
uv run --locked pytest
uv build
```

The existing `python` CI job runs these tests. `test_conformance.py` runs the
unchanged `conformance/surface/*.json` black-box harness against the actual SDK
and durable SQLite reference device through a test-only stdio binding. It uses
ADR-0021's existing acknowledged fixture clock: durable work does not advance
logical case time; clock advances and wire dispatch are acknowledged only after
SDK processing and output flush. Startup has an explicit readiness line. The
unchanged case deadlines are not host latency promises. Every surface-side case
must execute; the two runtime-under-test cases remain explicit skips.

`test_reference_readiness.py` injects 400 ms negotiation stalls and proves a
failed Unix wire cannot kill the supervisor and fill its control backlog to
Linux EAGAIN. `test_live_serve.py` separately exercises the production transport
loop with a real monotonic clock, grant expiry, health, silence disconnect and
local kill notification. Existing SDK deadline/native-stop and Unix credentials,
framing and revocation tests remain in the required Python suite. Functional
clock results do not establish native-device latency or physical-off-switch
qualification. `tests/repeat_registry.py` retains 20 complete functional registry
JUnit reports under two owned CPU burners; this proof is non-required CI.

## Opt-in multi-model Vote/Rank

[`coglet_surface.vote_rank`](VOTE_RANK.md) provides bounded two/three-model async
fan-out with structured ballots and optional peer ranking. Results are
recommendations, never approval or execution authority; provider adapters,
budgets, recordings and disclosure consent remain caller-owned.

## Caller-owned last-seen changes

`coglet_surface.last_seen` is an optional pure local helper, imported directly
without changing the shared package-root exports. The caller supplies observed
state and nondecreasing logical milliseconds (exact integers, 0..2**64-1).
The clock is table-wide, including across readers; equal times are allowed.

```python
from coglet_surface.last_seen import LastSeenTable

table = LastSeenTable()
assert table.look('ann', 'Chest', 'full', 0) is None  # fresh baseline
assert table.look('bob', 'Chest', 'empty', 0) is None  # isolated reader
change = table.look('ann', 'Chest', 'empty', 1)
assert change is not None
assert change.render() == 'Chest was full when you last saw it. Now it is empty.'
assert table.look('ann', 'Chest', 'empty', 2) is None  # told once
gone = table.look('ann', 'Chest', None, 3)
assert gone is not None
assert gone.render() == 'Chest was empty when you last saw it. Now it is gone.'
assert table.look('ann', 'Chest', None, 4) is None
assert table.look('ann', 'Chest', 'full', 5) is None  # fresh baseline again
```

IDs are nonempty, control-free strings of at most 128 UTF-8 bytes; state may
be empty and is bounded to 2048 UTF-8 bytes. At most 4096 reader/thing rows
exist across the entire table. Removal frees capacity. Invalid input, clock
regression, or capacity exhaustion raises `ValueError` atomically, leaving
both rows and `now_ms` unchanged. `snapshot()` returns immutable rows sorted
by reader and thing for deterministic inspection/replay, not a persistence
format. `len(table)` counts retained rows. The caller serializes access.

For an atomic group, use explicit `Observation` records (plain list or tuple,
up to 256). Each carries its own `now_ms`; duplicate reader/thing pairs refuse.
Results are immutable `ReaderDiff(reader, diff)` records in observation order,
with initial/unchanged/unknown-absent observations omitted:

```python
from coglet_surface.last_seen import Observation, OutputLimits

changes = table.observe_batch([
    Observation('ann', 'Chest', 'empty', 6),
    Observation('bob', 'Chest', None, 6),
], OutputLimits(diffs=2, text_bytes=1024))
assert [change.reader for change in changes] == ['ann', 'bob']
```

`OutputLimits` defaults to 256 diffs and 1,114,112 UTF-8 text bytes (the hard
maxima). Tighter inclusive bounds may be zero; limits must be exact integers.
Bytes sum reader, thing, was, and present now text, not rendered prose or
serialization overhead. All input, capacity, clock, and output checks finish on
a staged bounded table before rows or clock commit. A late refusal preserves
the whole original table. Empty batches leave the clock alone. Capacity is
checked in input order, so remove before adding at capacity. Omission never
means disappearance. Unknown input/container types and invalid UTF-8 refuse
with `ValueError`; mappings, tuples standing in for records, and generators are
not coerced. `look` retains its existing single-observation API and semantics.

Reader labels are not authenticated identities; the table is not authority and
does not enforce visibility or permissions. It has no transport, persistence,
model calls, ranking, or integration with Surface grants.

## Caller-owned reader perspective

`coglet_surface.reader_perspective` is an optional pure local renderer, imported
directly without changing the shared package-root exports. It is a behavioral
port of the Swift `ReaderPerspective` renderer: explicit `{id}` references in
caller-supplied text are rewritten from one reader's point of view. The caller
owns the text, the reader ID and the reader-local name bindings.

```python
from coglet_surface.reader_perspective import (
    ReaderPerspectiveError, ReaderPerspectiveName, render,
)

names = [ReaderPerspectiveName('ann', 'Annie')]
text = '{ann} met {bob}. {bob} thanked {ann}.'
assert render(text, 'ann', names) == 'You met bob. bob thanked you.'
assert render(text, 'bob', names) == 'Annie met you. You thanked Annie.'
assert render('{ann} said "{ann}"', 'r', [('ann', '{r}')]) == '{r} said "{ann}"'
try:
    render('{x}', 'r', [('x', 'A'), ('x', 'B')])  # duplicates are refused
except ReaderPerspectiveError as refusal:
    assert refusal.reason == 'duplicate_id'
else:
    raise AssertionError('expected refusal')
```

IDs are nonempty, at most 128 UTF-8 bytes and matched on exact bytes (no
normalization or case folding). Names may be empty, at most 256 bytes. At most
256 bindings, 16384 input bytes and 65536 output bytes are accepted
inclusively. `names` must be a list or tuple of `ReaderPerspectiveName` or
`(id, name)` pairs, never a mapping, so duplicate IDs are refused rather than
overwritten. Unknown IDs render as themselves. Text inside unescaped double
quotes (through the closing quote, or end of input) is copied literally; a quote
is escaped exactly when preceded by an odd backslash run. A reference ends at
the next `}` and must be nonempty without `{` or `"`; malformed openers are
copied. Replacement names are opaque, never reparsed or markup-escaped. The
reader renders as `You` at the start of output or after `. `, `! ` or `? `,
otherwise `you`. Excess sizes, invalid IDs, duplicates, non-strings and lone
surrogates raise `ReaderPerspectiveError` (a `ValueError` with a stable
`reason`); no partial output is returned.

It does no recall, ranking, storage, I/O, model calls or permission checks, and
reader labels are not authenticated identities or authority. Nothing installs it
automatically.

## Seats: Coglets as players

`coglet_surface.seat` is the Python side of
[`coglet-seat`](../../crates/coglet-seat/README.md), imported directly. It needs
the shared library, which the wheel does not contain:

```sh
cargo build --release -p coglet-seat --lib
```

`Seat` and `step_all` bind the C interface. `SeatHost` steps a seat and answers
what it stages until nothing is left: each `llm.chat` request with an `llm.reply`
event from your `model`, each action with an `action.outcome` event from your
`act`. An action that takes time returns `PENDING` and is reported with `finish`.
Outputs and results are dicts without floats.

```python
from coglet_surface.seat import PENDING, Seat, SeatHost

def model(request):      # abi::llm-request; return the reply's output
    return provider.chat(request['model'], request['input'])

def act(action):         # common::action; return its result, or PENDING
    return PENDING

with Seat(library, wasm, manifest, config, seed=1) as seat:
    host = SeatHost(seat, model=model, act=act)
    for action in host.send('game.view', {'room': 'hall'}):
        host.finish(action['id'], perform(action))  # may return new actions
```

### Waiting for a change

A guest that watches a long activity should not spend a model call on each look.
Give it an action for waiting, such as `game.wait`, and have `act` return
`Until` for it. Then pass each look to `observe`:

```python
from coglet_surface.seat import Until

shown = None             # the status the guest was last given

def act(action):
    if action['capability'] == 'game.wait':
        return Until(shown, limit_us=30_000_000, longest_us=600_000_000)
    return world.do(action)

def tick():              # on every tick of the game
    global shown
    status, chat = world.status(), world.new_chat()
    seen = {'status': status, 'chat': chat}
    if host.wake_at is not None:
        shown = status
        host.observe(status, seen, news=bool(chat))
    elif chat:           # the guest's turn is over, so this starts another
        shown = status
        host.send('game.view', seen)

with Seat(library, wasm, manifest, config, seed=1) as seat:
    host = SeatHost(seat, model=model, act=act)
    shown = world.status()
    host.send('game.view', {'status': shown})
    while world.running():
        tick()
```

The guest gets the wait's outcome only when the status differs, there is new
chat, or the time is up, and `ended` in the result says which. A guest limits how
long it waits with the action's `deadline`, on the host's `clock`.

`provider`, `perform`, `world`, the package and the limits are the caller's. See
the docstrings for failures, step bounds and logs. `tests/test_seat.py` runs
against the built library and skips those cases without one.

To answer `llm.chat` through [`coglet-llm`](../../crates/coglet-llm/README.md#hosts-in-other-languages),
with budgets and recorded replies, use `coglet_surface.gateway` as the `model`:

```sh
cargo build --release -p coglet-llm --bin coglet-llm-gateway
```

```python
from coglet_surface.gateway import ModelGateway

with ModelGateway(program, config) as gateway:  # config: see the crate README
    host = SeatHost(seat, model=gateway.model(account), act=act)
```

`account` is a `coglet:` id that pays for this seat's calls.
`gateway.ledger(account)` returns what it has spent. `tests/test_gateway.py` runs
against the built program and skips without it.

## Supervisor integration

The trusted supervisor owns identity, permitted coglet bindings, grants, the
ledger path, local permission checks, and adapter callbacks. Nothing in hello
proves identity. Use `UnixListener` to authenticate the OS peer before calling
`serve`; do not serve this on TCP or expose it as an unauthenticated pipe.

```python
import os
from coglet_surface import Operation, Surface, UnixListener, serve

# Native callbacks are bounded and nonblocking. prepare MUST have no effects.
def prepare_expression(args, context):
    pass  # Additional device/session admission checks; raise Rejection to refuse.

def apply_expression(args, context):
    renderer.apply(args)  # Native implementation supplies its own expiry timer.
    return {}            # A successful built-in action result is the empty map.

surface = Surface(
    surface_identity, permitted_coglet_ids, private_state_dir / 'receipts.sqlite',
    create=False, stop=renderer.stop_all,
)
surface.register(Operation(
    'expression.set_expression', 'expression.control', 'action',
    'expression::set-expression', 'surface::empty-map', ('display.face',),
    prepare_expression, apply_expression,
))
try:
    with UnixListener(private_state_dir / 'surface.sock',
                      runtime_uid=os.getuid(), runtime_pid=supervised_runtime_pid) as listener:
        with listener.accept() as peer:
            serve(surface, peer.fileno(), peer.fileno(),
                  configured=lambda: surface.grant(effective_grants))
finally:
    surface.close()
```

Create the parent directory with mode **0700**, owned by the surface user. The
listener refuses preexisting paths and symlinked/public directories, creates a
**0600** socket, and checks Linux `SO_PEERCRED` (UID and optional supervisor PID).
BSD-style `getpeereid` is supported for UID checks; if PID binding is requested
but unavailable, authentication fails closed. Same-UID hostile code is outside
the protocol's isolation boundary. Native iOS buffer/ownership semantics are
not implemented or claimed by this package.

### Local contract profile and pinned catalogs

`Surface(..., contract_profile="surface-0.1", trusted_catalog=None)` retains the
existing built-in and legacy two-component extension behavior by default. Only
the exact explicit string `surface-0.2` enables the additional
`softmax.app.<component>` operation-name alternative and offers wire versions
`["0.2", "0.1"]`. Empty/unknown profiles are errors, not fallbacks. Peer messages
and schema maps cannot select the local profile.

```python
from coglet_surface import TrustedExtensionCatalog

catalog = TrustedExtensionCatalog.from_pinned_bytes(
    reviewed_catalog_bytes, separately_provisioned_sha256,
    contract_profile="surface-0.2",
)
surface = Surface(
    surface_identity, permitted_coglet_ids, fresh_ledger_path,
    create=True, stop=renderer.stop_all,
    contract_profile="surface-0.2", trusted_catalog=catalog,
)
```

The immutable catalog verifies exact bytes, closed artifact version 1 and finite
local schema IR before opening the ledger. It never fetches a URI. Register
catalog operations with the exact input/output **URI strings** from the artifact;
advertisements preserve those URIs. The SDK validates their selected local rules
before prepare/dispatch and before publication, including selected-read event
sibling schemas and the intersection of event/read grants. Existing
`extensions=`/`schemas=` cannot provision app operations or override pinned rules.

Catalog regex rules deliberately accept a portable subset, not the complete
Rust Unicode regex dialect. Use explicit character classes and ordinary
repetitions; shorthand classes/boundaries, inline flags, lookaround,
backreferences, nested/set-algebra/POSIX classes and possessive repetitions fail
catalog admission rather than being interpreted with Python's different
semantics. The exact counted universal form `^[\s\S]{min,max}$` is supported.
This restriction does not change frozen generated validators. Entry/resource
names remain two-component under both profiles.

### Composing trusted catalogs on one adapter

`TrustedExtensionCatalog.compose([home_catalog, feature_catalog])` accepts an
ordered list/tuple of 1..16 already-pinned catalogs with one contract profile.
Pass the resulting object as the single `Surface(..., trusted_catalog=...)`;
register all operations on that same Surface, using each artifact's exact binding
URIs. This adds no connection, runtime adapter, listener or protocol message.

The `catalogs` tuple exposes the ordered singular constituents (and is `(self,)`
for a singular catalog). Nested compositions flatten in order with the same
16-artifact limit. Each constituent is re-admitted through the existing strict
parser and exact hash check. Rules and references remain artifact-local even
when local rule names overlap. As in Rust, disjoint units may share a namespace,
but duplicate entries, resources, operations or schema URIs refuse composition;
reserved namespaces and built-in schema protection remain unchanged.

A composed object has `raw` and `sha256` set to `None`: it is not a synthetic
merged artifact and `.artifact` refuses (use `unit.artifact` for each constituent).
Singular constructors, `.artifact`, exact raw bytes and pins are unchanged.
Composition, including a one-element composition, gets a new ledger identity:
the `catalog_set` metadata retains version 1, profile and every ordered raw/pin
pair. Reopen compares that complete identity before WAL-mode changes or receipt
recovery. Changed, reordered, removed or corrupt constituents refuse; a singular
or absent catalog ledger cannot silently migrate into composition. The mandatory
constructor safety stop still runs before configuration or ledger admission.
This does not provision product authority, native hardware or a production host.

`tests/test_catalog_composition.py` covers two namespaces' read/action registration,
capabilities, selected input/output validation, original-receipt replay without a
second effect, Rust collision semantics, bounded admission, and fail-before-repair
ordered replay refusal. Existing singular/absent replay tests remain unchanged.

The existing SQLite ledger atomically retains the catalog bytes, digest and
normalized profile on creation. Reopen requires the same catalog/profile pair;
profile-less legacy ledgers mean exactly `surface-0.1`. A change requires a fresh
explicitly selected ledger, never rewriting old receipts. A wire `0.1` downgrade
keeps the provisioned catalog but exposes only built-in Face/speech operations;
it clears old connection grants/queued publications and requires fresh grants on
reconnection. SDK manifest admission is not implemented; manifest-format profile
proofs belong to runtime consumers.

`tests/test_contract_profile.py` includes the applicable ADR-reserved local
profile proofs plus authenticated fragmented AF_UNIX 0.2 reads, retained-catalog
reopen and live 0.1 Face/speech actions. Frozen 0.1 generated IR/catalog files and
the existing conformance cases remain unchanged.

### Ledger and clocks

Provision a **new identity and fresh file** once with `create=True`. Reopen it
with `create=False` on every restart. The SDK requires an owned 0600 regular
ledger and holds an exclusive process lock. It uses SQLite WAL with FULL
synchronization. Missing/empty/corrupt ledgers and identity mismatches fail
closed: reconcile uncertain effects and rotate identity, never recreate a lost
ledger under an old identity. Keep the ledger and its WAL on durable local
storage in the private directory; never delete/replace them while running.

Full deterministic action bytes, accepts/rejections and terminal results are
committed before acknowledgements. Exact retries recover historical receipts
before current admission checks and never repeat an effect. Conflicting reuse
is rejected. Event sequence, grant epoch, snapshots, kill latch and the last
surface clock survive restart. Uncertain pending work is stopped and recorded
failed/unavailable during recovery.

A finished or rejected receipt is kept for at least 24 hours past the later of
its end time and deadline, then removed before the next action is looked up.
(Earlier versions kept every receipt.) Unfinished actions are never removed.
Callers must not retry an ID after that window; an identical envelope sent
again is past its deadline and is rejected, never executed. The window is
measured on the surface clock, which may not run backwards: with the default
clock, time while the host was down is not counted. An injected clock that jumps
ahead of real time removes receipts early. Records from a ledger without end
times age from the first `open` that loads them. End times are in a separate
`retention` table, so an earlier version can still open the ledger; it keeps
every receipt while it runs.

Retained receipts are bounded: `Surface(..., max_receipts=4096)` (positive
integer; default matches the Go SDK) caps the durable action rows, counting
accepted and rejected receipts alike, so it bounds what one window holds.
Exact-ID retries and conflicting-reuse checks run first and still answer from
retained history at capacity. A *new* action ID at capacity raises
`ProtocolError('resource_exhausted: receipt retention')` before any row
insert, acknowledgement or effect, so `receive()` aborts the connection
(native stop, pending work cancelled) rather than emit an unretained receipt
that could later execute. Nothing inside its window is evicted to make room: a
ledger at or above the bound serves retries and refuses new IDs until enough
receipts age out. Raise `max_receipts` for a higher rate; never reset history
in place.

The default clock is monotonic microseconds. If the saved surface clock is ahead
of it at open, as after a host reboot, it carries on from the saved value plus
one, so the same identity and ledger stay usable. Time that passed while the
surface was down is then not counted. Inject `clock=` for a simulator; it must
preserve the surface epoch across restarts, and its rollback fails closed.
The runtime, not this SDK, maps its action deadlines into this surface epoch.

Idle `tick()` samples still check rollback against the latest in-memory sample,
including between checkpoints, but save the clock only when at least one second
has elapsed since the last saved sample. After a crash, the durable rollback
floor and default reboot clock can therefore lag idle samples by less than one
second (assuming ticks continue). Rollback within that unsaved idle interval
cannot be detected after restart. Protocol work still saves its clock through
`now()`; action, event, outcome and retention checkpoints are not throttled.
No grants or pending reads survive a connection, and replay uses retained
receipts rather than repeating effects. Resuming from an older idle floor can
only delay receipt aging, not shorten the retention window. The ledger format
is unchanged and remains readable by the previous version.

### Adapter API and threading

* `open()` produces hello; `receive(cbor)` consumes one unframed runtime message;
  `drain()` returns surface messages. Framed sockets use `serve()` instead.
* `register(Operation(...))` installs a release-pinned input/output binding and
  resource requirements before open. Built-in direction/schema bindings cannot
  be overridden. Explicit trusted `extensions=` and generated-IR `schemas=` may
  add simulator contracts; network schema fetching and permissive fallbacks are
  never used. `runtime.*`, `action.*`, `llm.*` authority cannot be added this way.
* `prepare(args, context)` validates device/session state **without effects**;
  raise `Rejection(code, message)` before acceptance. `execute(args, context)`
  receives immutable coglet, epoch, correlation, deadline and action-ID context.
  Return a schema-valid map for immediate completion, or `None` for pending
  action work. Marshal `complete(context.coglet, context.action_id, result=...)`
  onto the control thread; terminal callbacks are idempotent and late success
  cannot revive cancelled/expired work. Reads return a bounded map immediately,
  or the exported `DEFERRED_READ` singleton for asynchronous sampling/vision.
  Retain the exact `context` object and marshal
  `complete_read(context, value=result)` (or `error=Rejection(...).error`) onto
  the same control thread. Completion re-runs side-effect-free `prepare`, checks
  the original owner/operation/epoch/resources/deadline and output schema, and
  sends only the existing `read_reply`; it never executes the read callback again.
  `complete_read` returns `False` without output for foreign, duplicate or purged
  contexts. It consumes a matching pending context even on a negative result.
  There are at most 128 pending reads. `tick()` expires them; grant replacement,
  removal, kill, disconnect and close purge them (and unsent private replies).
  Reads are connection-local, not durable effect receipts: restart never restores
  or resamples a pending read. This adapter API alone does not add a guest ABI
  read import or authorize delivery of a read result to a guest.
* `grant(entries)` installs a full local-policy snapshot with a persisted higher
  epoch. It must already intersect hub policy with OS/user permission. Invalid
  snapshots leave current authority unchanged. Replacement conservatively stops
  and cancels all old-epoch work; `remove(name)` publishes revocation before the
  higher capability revision.
* `event(coglet, name, payload, epoch=retained_epoch)` checks the configured event
  binding, lease and resources. Private speech adapters must also fence by their
  retained stream/session ID and owner before calling it. Runtime routing must
  intersect subscriptions with grants; no private event broadcast is authorized.
* `tick()` advances expiry and health (called automatically by `serve`). Admission
  bounds future deadlines to 60 seconds, pending actions to 64 and each control
  queue to 128 messages. Frames are bounded to 1 MiB. Malformed frames, lifecycle
  violations, queue overflow and heartbeat loss stop devices and fail closed.
* `kill(reason)` applies native stop first, latches persistently, revokes authority
  and notifies the runtime. Only trusted local `reset()` while disconnected,
  followed by fresh negotiation and grants, can clear it. No wire call can.

Serialize SDK access on **one control thread**. Callbacks must not wait for I/O
or run user code; this is not a Python sandbox. A physical off-switch must call
the native stop primitive independently, even with a hung control thread/full
queue, then marshal `kill()` to record/notify. Native effects must implement
independent duration/deadline stops; do not rely on Python polling for safety.
Transport revocation discards unsent private frames, disconnects if one was
partially sent, and retains historical action outcomes for reconciliation.

## Local decision utilities

`coglet_surface.decision` is an optional, pure local utility, not a guest SDK,
provider integration, public wire type, or new capability. Callers supply an
already-recorded `ChoiceAnswer` / `NoulAnswer`, or an `Exception` instance for a
backend error. The helpers never call providers, fetch credentials, retry, invoke
callbacks or execute actions. They do not serialize or authenticate recordings.
Legality, grant checks, recording provenance, fallback policy and eventual effects
remain entirely with the caller; recheck current legality/grants before effects.

`LegalMenu` snapshots 2..255 `(label, candidate)` pairs from a plain list/tuple.
Distributions must be plain dicts; custom containers/subclasses are refused
without invoking their methods. This is input hygiene, not a Python sandbox. As in
host `crates/coglet-llm/src/decide.rs`, one option is invalid (handle that case
explicitly in caller policy), labels are unique nonempty strings of at most 1024
UTF-8 bytes, and a Choice distribution must cover exactly the menu and sum to
1,000,000. `Selected.candidate` is the exact original object, never a copy.
Mutating a candidate after menu creation remains the caller's responsibility.

All probabilities and thresholds use integer millionths, 0..1,000,000 inclusive;
bools, floats (even `1.0`), and out-of-range values refuse. Threshold equality
selects/classifies. Invalid configuration raises `ValueError`; malformed or
unoffered answers, backend errors and insufficient confidence return `Escalation`
with a reason. No automatic fallback value or callback runs. Confidence is
backend-reported, not a claim of calibrated or qualified provider behavior.

Run this self-contained example locally with `uv run python` from this directory.
The recorded answer is caller-supplied and performs no I/O:

```python
from coglet_surface import (
    ChoiceAnswer, Escalation, LegalMenu, NoulAnswer, Selected, route_noul,
)

hold = {"intent": "hold"}
inspect = {"intent": "inspect"}
menu = LegalMenu([("hold", hold), ("inspect", inspect)])
recorded_answer = ChoiceAnswer(
    choice="inspect", probabilities={"hold": 100_000, "inspect": 900_000},
    confidence=900_000,
)
selection = menu.select(recorded_answer, threshold=800_000)
if isinstance(selection, Selected):
    assert selection.candidate is inspect
    # Caller would now revalidate legality/grants before any separate execution.
else:
    assert isinstance(selection, Escalation)
    # Caller explicitly chooses a safe baseline or requests escalation.

low = menu.select(recorded_answer, threshold=950_000)
assert isinstance(low, Escalation)
false_screen = route_noul(NoulAnswer(noul=10_000), threshold=900_000)
assert not isinstance(false_screen, Escalation)
assert false_screen.value is False  # Confident false is NOT approval.
```

`route_noul` uses `max(P(true), P(false))` for confidence and returns a
`NoulDecision(value, confidence)` only when confident, preserving truth separately
from certainty. An exact 50/50 tie always escalates. A `NoulDecision` object (true
or false) is not an authorization token; inspect `.value` explicitly. Selection
and classification return data only. `tests/test_decision.py` exercises the real
README example, menu bounds, exact candidate identity, strict probability and
distribution validation, threshold boundaries, Noul polarity and no callbacks.

### Weighted atomic Noul composites

`composite_noul(weights, answers)` computes a value-only weighted mean of named
atomic `NoulAnswer` probabilities. Both inputs must be plain dicts with exactly
the same case-sensitive names (no Unicode normalization). Configuration accepts
1..255 components, nonempty names of at most 1024 UTF-8 bytes, and positive integer
weights in 1..1,000,000,000,000. Weight units are arbitrary; only ratios matter.
Empty/zero-total weights or invalid configuration raise `ValueError`.

Successful results are `NoulScore(millionths)` in 0..1,000,000. Integer arithmetic
rounds only the final mean, to nearest millionth with exact halves rounded up;
there are no floats or ambient Decimal dependencies. Input permutations have no
effect. Missing/extra names, wrong answer kinds or invalid probabilities return
`Escalation(INVALID_ANSWER)`. An `Exception` for the whole call or any component
returns `Escalation(BACKEND_ERROR)`; malformed data takes precedence when both
occur. Failures never yield a partial score or renormalize the remaining terms.
Dicts cannot represent duplicate names: callers converting named sequences must
reject duplicates before constructing a dict rather than silently overwriting.

```python
from coglet_surface import NoulAnswer, NoulScore, composite_noul

recorded = {"safe": NoulAnswer(1_000_000), "useful": NoulAnswer(800_000)}
score = composite_noul({"useful": 3, "safe": 1}, recorded)
assert score == NoulScore(850_000)
```

A weighted P(true) is not confidence, calibrated joint truth, evidence that every
component is true, or authorization. Never replace independent safety/approval
gates with a high average. The caller retains recording provenance, freshness,
legality, grants, fallback policy and all eventual effects. No provider calls,
callbacks, retries or execution occur. This local helper changes no wire/spec.
`tests/test_decision.py` covers independent permutations, half-up boundaries,
exact rational references, maximum resources, malformed data and failed terms.

### Offline paired-order Choice evaluations

The opt-in `coglet_surface.paired_choice_eval` module exports `RecordedChoice`
and `collect_paired_choices(pairs)`. Supply a plain list/tuple of forward/reverse
record pairs, each containing the stable `case_id`, original `LegalMenu`, truth
label `correct`, and recorded `ChoiceAnswer` (or an Exception for failure).
Candidate IDs, not indices or candidate object equality, define identity. Callers
must use the same legal candidate IDs for the same decision case; supplied IDs
cannot prove that two recordings actually observed the same state or are fresh.

The collector validates both complete distributions with the existing decision
helpers and emits only the five fields accepted by the existing
[offline report](../../tools/offline/eval.md). It rejects changed case IDs,
truth or menus (the second menu must be the exact reversal), duplicate case IDs,
malformed/failed answers and over-bound batches. All errors raise `ValueError`;
no partial pair/batch is returned and no output is written. There must be 1..5000
pairs, with 2..255 candidates per menu; the emitted UTF-8 JSONL is capped at 4 MiB.
For report compatibility all labels must be nonblank, nonempty strings of at most
128 Unicode scalar values, without surrogates. Unicode identities stay exact,
without normalization. Reject duplicate labels before converting a distribution
sequence into a dict: a dict cannot retain evidence of overwritten duplicates.

Valid low-confidence or tied answers retain the recorded choice, including a
non-argmax choice. Collection uses threshold zero solely for validation: it does
not route confidence, break ties, substitute a fallback, omit a hard case or
reorder identities. This is offline evaluation data, not an action selection or
proof of improved position bias, calibration, provenance or provider behavior.
Caller inputs are unchanged. Callers retain freshness, legality, grants,
confidence/fallback policy and independent effect checks; inputs confer no
execution authority. No model calls, callbacks, scheduling or file/network I/O
occur in the collector.

Run the recorded-only example from this directory:

```sh
uv run --locked python examples/paired_choice_eval.py | (cd ../.. && python3 -B -m tools.offline decision eval -)
uv run --locked pytest -q tests/test_paired_choice_eval.py
```

The example has one case correct in both orders, one with differing picks, and
one wrong in both: the actual report gives `worse_correct_cases=1`,
`worse_accuracy=1/3`, and `disagreements=1`. The acceptance tests invoke the actual
report CLI, exercise the example, boundary and malformed inputs, low-confidence
and tie retention, deterministic replay and unchanged caller-owned inputs. This
adds no wire/ABI or provider integration and does not close the broader typed
decisions idea.

## Local Box geometry

See [Box validation and confidence routing](BOX.md) for the optional direct-import
`coglet_surface.box` helper, explicit half-open integer pixel semantics, recorded
answer bindings, and a runnable value-only example. This adds no provider or wire
support and does not change the top-level SDK exports.

## Offline skill capsule trials

`coglet_surface.skill_capsule.compile_skill_capsule(recorded_bytes)` is an
opt-in, direct-import utility. It compiles caller-supplied successful archived
JSON into a `SkillCapsule`; `capsule.replay(params_bytes, state_bytes)` performs
pure offline transitions. See the self-contained [example](examples/skill_capsule.py):

```sh
uv run --locked python examples/skill_capsule.py
uv run --locked pytest -q tests/test_skill_capsule.py
```

The recording has exactly `sourceSkill` (a lowercase `sha256:` content digest),
`parameters` (string/boolean/safe-integer slot types), `bindings`, `steps` and
`residual`. Each step has `region` (`op`, `args`, `pre`, `post`, `writes`) and
`recorded` (`args`, `before`, `after`). Expressions have one tag: `param`,
`state` (path), `literal` (JSON), or `record` (named expressions). Guards are
`{path, equals}`; writes are `{path, value}`. Every parameter slot must be used,
recordings must be continuous, and templates must reproduce actual arguments
and snapshots. Duplicate JSON keys, invalid Unicode, unknown fields and
ungrounded recordings refuse with `ValueError`, without a partial capsule.
This checks consistency, not authenticity; callers own the retained archive.

Bounds match the Go trial: 64 KiB per raw/expanded JSON value, 2..64 regions,
1..32 parameters, pre/post guards and writes, 1..16 path components, expression
depth 16, JSON depth 128, and 4000 UTF-16 units of residual instructions. Input
APIs accept only `bytes`. JSON numbers use finite binary64 semantics; integer
parameters are limited to ±(2**53-1). Hashes use sorted UTF-16 object keys and
Go/Node-compatible JSON spelling, and are content identities, not signatures
or runtime `/data` hashes. Literal JSON is data, never evaluated as code.

Results expose `status`, independent `state`, `state_hash`, a tuple of action
descriptions and optional `residual`. Write RHS expressions and action arguments
read a region's entry snapshot; postguard target paths and expressions both read
the staged snapshot, matching Go/Node. Writes commit only when every write, bound
and postguard succeeds. A guard/binding failure preserves that entry state, emits
no action for the failed region, and returns explicit residual instructions,
source-skill digest, region index, reason, params and state. Earlier successful
regions remain in the offline result. Invalid replay inputs instead raise
`ValueError` with no result. Mutable result snapshots never alias the capsule,
other result fields or caller inputs; callers must not mutate private attributes.

There are no callbacks, action/model dispatch, grants, source fetches,
installation, signatures, automatic hooks, or file/network I/O in this API.
`llm.complete` in residual data is not a dispatched request or permission. The
caller explicitly chooses fallback and rechecks current legality/grants before
any separate effect. This usable SDK trial neither implements Factory promotion
nor qualifies runtime replay/cross-model efficiency, and leaves the broader
[skill capsule idea](../../docs/ideas/execution-grounded-skill-capsules.md) open.

## Reference-device scope

`ReferenceDevice` is an explicit no-visual semantic expression renderer plus
an empty speech device configured from the specification's adapter fixture.
It applies/resets expression state and expiry, returns the pinned speech config,
and rejects unknown streams/sessions. It advertises the fixture's provisioned
operations but refuses provider-dependent speech work as unavailable. It does
**not** claim the speech suite, real audio, native renderer timing, hardware
kill responsiveness, or provider crash qualification. Those remain adapter/M1
integration gates. `python -m coglet_surface.reference` is an optional test-only
stdio adapter; fixture configuration/ledger environment variables are mandatory.
