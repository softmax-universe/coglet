# Router 2.0 conformance integration

Target: current `spec/hub-protocol.md` router **2.0**, per the explicit disposition
on card `t_01a2084063ee0c84`. Presence 2.1 is separate. This does not restore 1.0
negotiation or any removed Git control method.

Run from the repository root:

    python3 crates/coglet-mock/run_router2_conformance.py

The runner builds the test-controls example, invokes the shared language-neutral
`conformance/run` harness with `router2-conformance.toml`, and checks every exact
backend/case identity. Failure, error, duplicate, missing case or skip is an error.
It exits **0** only when the coverage manifest has no pending acceptance and the
protected publication lane also passes on both backends (see "Final promotion");
any pending entry or `--no-publication` yields **2 (INCOMPLETE)**.

`conformance/hub2/` is the sole current fixture directory. It also retains isolated
receiver/publication inputs, which are not by themselves router 2.0 evidence. The first 18 cases port enrollment,
health, event admission and the pre-enrollment session fence; their deadlines,
negative expectations and payloads are preserved except the explicit version
and canonical runtime-wake name changes. The pre-enrollment start test proves
the Session gate, not runtime start policy.

Both registry entries run the exact same cases and fixture provisioning against:

- A local reference listener wrapping the production `Kernel`/`Session` APIs.
- `coglet_mock::hub::MockHub`, including its actual listener/session lifecycle.

MockHub intentionally shares Kernel policy. This is backend wiring parity, not
an independently reimplemented router policy. No fake method is installed on the
ALPN. The pipe bridge forwards unmodified frames into authenticated loopback
QUIC sessions. Test-only fixed invites use the producer's feature-gated local
provisioning API, not wire rewriting or direct fixture database provisioning.

Before the final reply, independent read-only SQLite connections check exact
allowlisted peers, hashed invite consumption and exact initial method grants.
The event cases additionally check all persisted event targets/payloads and
ordered admission audit records, cursors, retained batch bytes and source
watermarks against independently selected admitted request indices, not observed
replies. Observer controls commit deliberately corrupt state variants and require
refusal; no observer performs migrations or repairs. Mock listener panics and
teardown failures propagate through `shutdown_checked`.
The harness requires the peer's clean exit so a late oracle failure cannot pass.

`router2-coverage.json` retains all 60 original case identities plus additional
normative acceptance groups. Pending entries are unfinished, not retired or
skipped-away coverage. Removed Git publication/fetch scenarios need meaningful
signed-patch or log-stream replacement proofs; copying their names into a passing
report would not qualify them. Native runtime/manage, all-method relay, scoped
receipt recovery, saturation/crash and build/replay coverage are still required.

Local observer/gate controls:

    cargo test --locked -p coglet-mock --features test-controls --example router2_mock_peer
    python3 -m unittest discover -s crates/coglet-mock/tests -p 'test_router2*.py'

No full acceptance, final exact-head approval, CI qualification or merge is
implied by this staged implementation.

## Raw patch transfer tranche

`router2_peer patch` places the actual runtime `DeviceHandler` on the device side
of either router's accepted, negotiated 2.0 encrypted connection. The harness
sends the actual request, chunk/end frames and malformed vectors. A trusted-local
raw-connection seam preserves malformed input without Session client validation.
It supplies no protocol replies and does not qualify Kernel sender policy:
operator authorization and the all-method relay matrix remain additional gates.

`generate_router2_patch_cases.py` generates reproducible input bytes with neutral
CBOR, Python SHA-256 Git-tree hashing and OpenSSL Ed25519 signing. These test keys
and synthetic valid ABI/provenance bytes are not a qualified builder/transform,
native guest execution or publication replay. The initial patch crosses the
65536-byte credit window; an exact retry preserves one original operation.

Hash mismatch and offset gap require the actual QUIC application reset **1** with
no trailing bytes. Clean FIN, other codes, timeout, generic bridge failure or
extra data do not qualify. This exercises the malformed-transfer reset rule in
`spec/hub-protocol.md`, not a synthetic typed refusal. A forged signature instead
requires the actual receiver's `unauthenticated` reply. Each negative case first
stages a valid original patch, then proves its state did not change.

Before the final reply or clean bridge exit, an independently reopened read-only
SQLite transaction checks exact original request/intent digest/signed bytes,
peer/device/authority pins, immutable receipt, actor/ticket audit and verified
staging files/revision/generation/original ID. The separate installed watermark
table stays empty: the preinstall generation is retained in staging, not a live
installation. No live service/WAL or temporary upload may remain. Independent
committed SQL corruptions and partial-upload controls test observer sensitivity.

Only the three equivalent historical transfer-rejection identities migrate to
new `patch-*` names. `patch-staging-retry` is supplemental. In particular,
(Historical note at this tranche; `git-push-activate` is now backed by the protected publication lane, see "Final promotion".) Verified staging alone is not activation. Installed
CAS, tail cursor/restart, native receiver, original actor/ticket receipts,
saturation/crash, qualified build/replay, CI, exact-head review and merge remain.

Additional narrow checks:

    cargo test --locked -p coglet-mock --features test-controls --example router2_peer
    cargo clippy --locked -p coglet-mock --features test-controls --example router2_peer -- -D warnings
    cargo clippy --locked -p coglet-mock --all-targets --features test-controls -- -D warnings


## Original receipt scope

The same actual runtime peer also checks the applied original patch receipt,
an unknown ID and a known original ID requested by another actor. The foreign
actor is provisioned with both `hub.receipt` and `manage.patch` authority; the
read-only SQL observer checks these scopes exactly. `not_found` follows current
2.0's nondisclosure semantics, not the obsolete legacy `permission_denied`
expectation. All reads preserve the exact original staging/receipt/audit rows.
These two negative identities migrate; `receipt-original-scope` is supplemental.
Those initial controls alone are not ticket-end/revocation/restart or all-method
receipt qualification. The installed receipt-reopen group below adds the actual
ticket-bearing durable lookup matrix; all-method relay remains separate.

### Ticket-bearing installed receipt recovery

`original-actor-ticket-receipt-reopen` uses the same neutral harness and actual
installed peer on both backends. Original mutations belong to a coglet actor and
a nonempty ticket. The schedule reads preinstall patch (SQL), installation
(install-specific WAL) and installed delta (managed WAL) receipts before and after
retiring and reopening the original handler/Authority/WAL on the encrypted link.
An unchanged original delta retry must retain exactly one effect and code cut.

Wrong actor, different ticket, omitted ticket and a separately pinned/delegated
target all have full receipt and original-method grants. They and an unknown ID
must receive the same complete `not_found` object. The original scope's patch and
install grants then expire while receipt, peer and delegation authority stay
live; the original IDs now also return `not_found`, including after reopen.
Finally the real local `Authority::end_ticket` removes the ticket scopes and
persists a tombstone: known and unknown IDs return `permission_denied` before
and after another reopen, while an unrelated live ticket stays nondisclosing.
These are local fixture controls, not invented protocol methods.

Every terminal after installation has an independent neutral expected checkpoint,
including each denial before any healing/reopen. Read-only SQL checks exact
current scopes, enrollment/grants, both signed delegations, ticket tombstones,
original requests/intents/signed bytes/receipts/audit and staged generations/files.
The strict original-WAL oracle checks original actor/ticket/method custody and
exact code history. Each receipt poll must also leave the original WAL bytes
unchanged. Complete errors plus EOF prevent private fields hiding in subset
matches. Committed isolated SQL and original-WAL projection mutants exercise
scope/ticket/grant/delegation/receipt/effect corruption refusal.

The whole-fixture completion limit is 120 seconds for this matrix only: it
includes all checkpoint/reopen work and the post-wire isolated SQL/WAL mutation
controls. An earlier 30-second completion limit interrupted a late SQL-copy
control after all wire operations had completed. Every wire request still has
its original 10-second deadline and every credit/terminal match its original
4-second window. All corruption controls and clean-exit verification remain
mandatory; a timeout or late panic still fails the case. Other installed cases
retain their 30-second completion limit.

`additional_implemented` binds completed additional groups to actual case lists;
the gate preserves the fixed union of six original additional obligations and
rejects overlaps, missing case references or dropped groups. Other pending groups
still force INCOMPLETE. This representative SQL/install/managed receipt matrix
does not claim every mutation producer, receiver-WAL inbox/write/cancel lookup,
Kernel sender policy, native guest execution or daemon SIGKILL/crash atomicity.
Synthetic ABI/provenance remains an installation prerequisite only.

## Committed log tail tranche

`router2_peer tail` places the actual runtime `DeviceHandler` on the device side
of either router's accepted, negotiated 2.0 encrypted connection. Trusted-local
signed staging plus `hub.install` is a prerequisite so `manage.tail_log` has an
installed identity; it is **not** `git-push-activate` or qualified publication.
Log bytes are produced by a synthetic Engine through `RuntimeService::run_next`
and the real committed WAL/log-stream boundary, not by expected-reply lookup.

`generate_router2_tail_cases.py` independently constructs compact sorted-key
JSONL (Unicode paths, stdout continuation offsets) and the wire schedule.
Credits 7/41/65536 are cumulative relative to `from_offset`. Foreign-actor
requests keep full original-method grants on the legitimate hub actor and
expect current `permission_denied`, not a withheld-grant side effect.
Handler/SQL/WAL reopen retires the original handler on the same authenticated
link; it is not daemon SIGKILL or process restart.

Before production reopen, an independent raw, read-only framed-CBOR parser
checks the original WAL checksum/chain and exact Python-constructed log bytes.
This narrow reader is not complete WAL semantic qualification: production
`RuntimeService::open` still checks the recovered highwater/bytes afterwards and
is explicitly not described as read-only. Partial/trailing/corrupt/reordered WAL
controls must be rejected without repairs.

The same suite now qualifies coglet actor+ticket scope, provisioned-then-ended
and omitted-ticket denials. The allowed ticket is not a bearer token for another
actor. Both no-credit and immediate-credit denial requests require a bounded
canonical error followed by EOF; log-first and error-then-log stream mutants
exercise the actual bridge guard. Request+immediate credit are coalesced into one
QUIC write to avoid the receiver's legitimate input-stop racing a second write.
These read-only cases require original WAL bytes to be unchanged. Positive hub
controls still read every original byte. Midstream revocation, all-method relay,
saturation/crash, qualified build/replay, CI, exact-head review and merge remain.

Additional narrow checks:

    cargo test --locked -p coglet-mock --features test-controls --example router2_peer
    cargo clippy --locked -p coglet-mock --features test-controls --example router2_peer -- -D warnings

## Current manage.read / manage.write / hub.status tranche

`router2_peer manage` places the actual runtime `DeviceHandler` behind either
router's accepted, negotiated 2.0 connection and sends every frame raw (one unary
stream per operation). It uses only canonical `manage.read`, `manage.write` and
`hub.status`; the removed debug names are not on the wire. Trusted-local signed
staging, `hub.install` and a synthetic Engine producing `/data/test.txt` through
`RuntimeService::run_next` are prerequisites only: not `git-push-activate`,
native guest execution or daemon restart.

`generate_router2_manage_cases.py` is neutral Python. It assembles the ABI wasm
and provenance, recomputes the ABI Git SHA-256 snapshot hash (`manage.read`
`snapshot_hash`, `manage.write.expected_hash`), and writes both the 17 cases and
`router2-manage-expected.json`. The peer refuses to run if its Rust code-tree hash
disagrees. Fixed identities and hub-write-path limits (`/data/[a-zA-Z0-9_./-]`)
come from the schema; `manage.write` carries actor/ticket in params, never context.

After each case the original handler is retired and `router2_manage_oracle.rs`
reads the original WAL bytes without opening production recovery or any writable
file handle. Its strict framed-CBOR checksum/chain reader rejects partial tails
without repairing them. It requires exact Python-expected base AND staged files
(code, data, logs), the full receiver (original request and independent CBOR intent
digest, scope, receipt, audit, all empty side ledgers) and staged changes. Denial
frames must be the exact bounded error object; private bytes in `error.message`
or unexpected result fields cannot hide behind the harness's subset matcher.
Denial cases (foreign/ended/missing ticket, read-not-write, stale
hash, path limits) expect the **unchanged baseline**, so an effect, a leaked
operation row or a corrupted committed file is rejected. The applied cases expect
exactly one applied receipt/audit/change; retry returns the same receipt and a
changed-intent retry is `conflict`; WAL reopen retains them. Oracle unit controls
mutate committed files, ledger, receipt, audit and staged-change rows.

Ten legacy identities migrate (read/status scoped/actor/ended/missing, read-not-write,
write-stale-snapshot). `manage-write-applied-retry`, `manage-write-path-limits` and
`manage-write-wal-reopen` are supplemental. Still pending: pause/step, inbox, queue
pressure, action expiry, durable queued/revocation crash atomicity, start-missing-capability,
native receiver, all-method relay, CI, exact-head review and merge. The gate remains
INCOMPLETE (exit 2).


## Durable inbox identity

`manage-inbox-durable-dedup` and `manage-inbox-conflicting-id` use actual
`hub.inbox` with actor in params. A stopped installed runtime stages the original
message atomically. Python independently serializes the exact indexed UTF-8 JSONL,
computes the message CBOR digest, snapshot hash, original request intent and
expected queued/applied audit. The original-WAL observer also requires exactly
one runtime.inbox wake and the reserved arrival ordinal. Own-source producer
seq=0 reserves source sequence 1 for that wake. Exact retry after handler,
authority and WAL reopen keeps the original receipt; changed intent under either
the original operation ID or a new operation with the original message ID is
conflict. Six new mutation controls remove/change/duplicate message and wake
custody. This is not a running native guest boundary, daemon SIGKILL or
queued-revocation/crash-atomicity proof; that proof is now the separate `queued-revocation-and-crash-atomicity` group below.

## Reserved namespaces and traversal

`manage-write-inbox-protected` and `manage-write-traversal` migrate the two
historical protection identities. They deliberately provision full `/data/`
write limits and original manage.write actor authority: denial cannot be caused
by a narrower `/data/notes/` prefix. Correct snapshot hashes still cannot replace
`/data/inbox.jsonl`, `/data/runtime/cursor`, dot/parent or empty components.
After each denial set, a valid write must apply and read back correctly. The
independent original-WAL oracle requires exactly that valid operation, receipt,
audit and staged change, and no side effect from any rejected request. These
are not native guest, sender-policy or daemon-crash qualification.

    cargo test --locked -j2 -p coglet-mock --features test-controls --example router2_peer
    cargo clippy --locked -j2 -p coglet-mock --features test-controls --example router2_peer -- -D warnings


## Installed signed-patch CAS and retained custody

`router2_peer installed` replaces the four historical `fetch-published-*`
identities with actual installed-state `manage.patch` cases. Each versioned
neutral case runs unchanged through both reference Kernel and MockHub listeners
into DeviceHandler: original-receipt retry; a generation jump followed by a
true delete/add delta; equal-generation conflict; older-generation and stale-base
conflicts followed by a working successor. The actual root patch and install
are sent over the wire with Python/OpenSSL signatures, not installed by a fake
success handler. A handler/Authority/WAL reopen on the same encrypted link checks
persistent custody, not process death or crash atomicity.

The fixture uses synthetic valid ABI/provenance bytes. It is installed CAS proof,
not qualified building, native guest execution, daemon restart or Kernel sender
policy. Those acceptance groups, including `git-push-activate`, were still pending at this tranche (see "Final promotion" for the final mapping).

The neutral Python generator independently computes signed root and delta bytes,
Git SHA-256 code trees, SQL patch intent and distinct peer/target-bound install
intent. All installed terminal operations have precomputed state checkpoints.
The peer checks original strict WAL bytes and read-only SQL immediately after
every terminal (including each refusal before any healing status, reopen or
successor), and on both sides of reopen. Exact SQL request/signed bytes/pins,
full receipt/audit contents, original staging file map and installed watermark
must match. WAL checks include immutable root identity/install scope/receipt,
full managed operation intent/scope/receipt custody, exact successful code cuts,
revision setup/patch/trace linkage, live tree/generation/files, and empty receiver
and dispatch side ledgers. Failed operations and retries cannot add a code cut.

Receipt replies compare complete closed objects, not subset error codes or
lossy normalized messages. The fixed implementation refusal wording is an
implementation-specific fixture expectation, not a new normative error wording.
Original source WAL bytes are never recovered/truncated by the observer.
Committed corruption controls modify only disposable SQLite snapshots (removing
immutability triggers there to model storage damage), plus in-memory projections
of actual original WAL. Each observer must reject altered files, watermarks,
original IDs/intents/scopes/receipts/audit/staging bytes, missing/duplicate code
cuts, wrong generations/setup/traces and corrupt/partial/reordered WAL. The source
SQL is opened read-only and original WAL is checked unchanged after controls.

    python3 crates/coglet-runtime/tools/generate_router2_installed_cases.py
    cargo test --locked -p coglet-mock --features test-controls --example router2_peer
    cargo clippy --locked -p coglet-mock --features test-controls --example router2_peer -- -D warnings

This remains a partial integration gate (exit 2 while any manifest entry is
pending), not the full both-backend zero-skipped acceptance or final ship review.

## Receiver action expiry and capability-withdrawal controls

`router2_peer action` runs the real native counter before and after authorized
`hub.actions` expiry rejections. Deadlines 0 and 1 are receiving-runtime logical
microseconds, not Unix authority-expiry seconds. The whole original strict WAL
must match independent counter, ledger, rejection and clock-anchor expectations
before the live-deadline control and before the healing native step. Original
requests and complete terminal accepts (including fixed implementation wording)
are retained exactly. Retry, changed-ID-envelope conflict, foreign-actor and real
grant-expiry probes cannot add dispatches, journal actions or unrelated custody.
The live deadline is numerically below Unix seconds and returns `unavailable`:
this rejection-only fixture has no adapter and does not qualify positive action
admission, Kernel clock mapping or sender policy. Those groups remain pending.

The action peer wraps the actual DeviceHandler with fixture-local callback tracing.
It preserves manage streaming and reply-publication delegation, records original
request IDs/methods, callback completion versus future destruction, the actual
Session deadline state and streaming rejection/transport-error distinctions. On a
receiver-frame failure it first copies the original WAL bytes and request/error/trace
into `failure-observed.wal` and `failure-observation.json` under the fixture root,
BEFORE intentional serving retirement or recovery. A failed WAL copy is recorded
without suppressing the request/error observation. The raw copy is not an
exclusive-lock-consistent terminal-state oracle.

After aborting the serving task, the fixture separately waits (boundedly) for the
observed callback futures to be destroyed: aborting Session's parent task alone
does not drain its JoinSet children. Underlying callback futures drop before the
observer guard signals retirement. The retained `handler-trace.json` includes an
active-callback count, so an undrained early-error snapshot cannot imply retirement.
Every error/panic keeps the original fixture root, printed as
`COGLET_ROUTER_FAILURE_CUSTODY`; successful fixtures still clean up. These are local
files and must be archived before an ephemeral worker workspace is destroyed.
Completion does not prove transport reply validation/publication, and callback
future destruction does not establish native blocking-worker retirement. A later
passing run does not diagnose a previously retained reset failure.

`router2_peer caps` installs an actual signed patch requiring `test.echo` under
capable policy, retires the stopped handler, and withdraws only its local catalog
entry. Refused `hub.start` must preserve exact original WAL bytes, install identity
and every original authority SQL table/schema immediately. A separate capable
receiver starts and executes a real native counter step. This case remains
SUPPLEMENTAL: current policy validation returns retryable `unavailable`, whereas
the original `start-missing-capability` acceptance requires `permission_denied`.
The legacy identity stays pending; passing this control cannot hide that gap.

    cargo test --locked -p coglet-mock --features test-controls,native-engine --example router2_peer
    cargo clippy --locked -p coglet-mock --features test-controls,native-engine --example router2_peer -- -D warnings
## Native active-boundary inbox cancellation

`native-inbox-boundary-queued` replaces the original `inbox-boundary-queued`
identity without using retired methods. `router2_peer boundary` installs a
minimal integer-only Wasm guest on the actual DeviceHandler behind either
backend. Its first native step commits with no host effects; its second enters
WAMR and runs until its admitted wall budget. Readiness requires the original
unresolved native attempt, not an artificial sleep or mock Engine latch.

The same neutral schedule sends `hub.inbox`, repeats the original request,
tries cancellation with a separately authorized foreign actor, and cancels with
the original actor, including an exact retry. Every complete response and every
receiver operation, intent, original request, actor scope, message hash,
cancellation row, pending order and intervention audit is derived independently
by `generate_router2_boundary_cases.py`. The original strict framed-CBOR WAL is
observed after EACH response while the native guest remains unresolved, before
any healing or recovery. All intermediate WAL states must lack an inbox append,
not merely the final state. Inner journal checksums, chain, exact inputs/files,
seeds, wake identity, first commit and real deadline abort are checked too.

The peer awaits real guest completion, never aborts it to manufacture a boundary,
then checks the immutable cancellation before and after a real receiver reopen.
Corruption controls mutate actual state projections, including a transient inbox
append in an intermediate non-journal frame. They never write or repair the
original WAL. HOLD uses an explicit 12-second protocol timeout around a four-second
native wall budget; the ordinary inbox/cancel requests retain their two-second
limits. Fixture grants cover the foreign actor too: its refusal proves original
receipt scope, not merely missing method authority.

This still uses trusted-local raw sender transport. It does not qualify Kernel
sender policy, all-method relay, daemon crash atomicity, or the
qualified build/publish/replay groups. The full gate remains incomplete until
all separately inventoried acceptance groups have real proof.

## Native mutation-queue backpressure

`native-queue-backpressure` now replaces the original `queue-backpressure`
identity on both backends. The peer installs the same integer-only guest with an
explicit eight-second wall budget and actual bulk-memory work (`memory.fill`),
then sends 255 distinct inbox admissions over the enrolled encrypted QUIC
connection. Together with the unresolved native step these occupy all 256 slots.
Readiness requires both authenticated status `pending: 256` and the complete
independently generated original receiver ledger, not a count or fabricated fill.
The registry allows 20 seconds for setup only; ordinary wire operations retain
their two-second deadlines. No production scheduling/queue limit is changed.

The neutral overflow request must return the exact nondisclosing retryable
`resource_exhausted` error and leave original WAL bytes unchanged while native
execution is still unresolved. The real guest must finish itself. Before any
teardown, the strict independent observer checks every original WAL frame and
both native journals. All admitted requests, intents, actor scopes, message
hashes, pending FIFO, original receipts and audit rows remain exact. Any naturally
materialized inbox prefix must have byte-exact independently serialized JSONL,
contiguous indices, chained boundary changes, snapshot hashes and one correctly
bound wake per line. The runtime-owned recovery driver must actually apply the
first original admission; the fixture observes its original receipt over QUIC,
never calls a direct drain/apply seam. Any unexpected admission failure fails
this stronger fixture rather than being relabelled acceptable pressure.

Mutation controls use actual observed projections, including missing original
custody, actor/intent/receipt/audit corruption, staged file/change/wake corruption,
transient admission-frame appends and inner journal checksum corruption. The
observer never repairs or reopens the original WAL. The synthetic local build
provenance remains only an install prerequisite, not build/replay qualification.
This is mutation-queue pressure, not reserved-stream fairness (see the saturated-stream section below) or Kernel sender
relay policy. Eleven separately inventoried acceptance groups remain incomplete.

## Production operator-session adapters

Both router listeners now serve through the production `Service::connection`
handler, not the bare Kernel. They own a separate `Service::run` task and abort
and join it during checked shutdown. The trusted-local `with_operator`
constructors accept explicit provisioning and an Executor whose signing identity
must match the endpoint. Defaults remain unprovisioned; merely accepting a QUIC
connection does not make it available for operator dispatch. The raw connection
accessors remain malformed-wire test seams, never sender-policy qualification.

`router2_service` exercises both listeners with a real DeviceHandler and an
authenticated Unix operator socket. An idle enrolled device must be dispatchable
without a later health probe or manual `Service::attach`. A separately reopened
sole Store checks the exact original status child, actor, omitted ticket and
uninstalled observation. Reconnect checks use a bounded local teardown watch
after the old connection's actual `serve`/detach/disconnect path; a stale token
cannot remove the replacement. The watch retains only the last completed local
teardown, not an unbounded history or a runtime-effect receipt.

    cargo test --test device --locked -p coglet-mock --features test-controls  -- router2_service::

This is adapter and observation proof only. It does not qualify a build, signed
publication, installed activation, native guest execution, blocking-worker
retirement, or any of the eleven remaining acceptance groups. Those remain
pending in the full gate until their own wire and durable oracles exist.

## Queued revocation and crash atomicity

`queued-revocation-and-crash-atomicity` is implemented by three real-wire cases
on both `router2-reference` and `router2-mock` (zero skips): `queued-revocation-ticket-end`,
`queued-revocation-grant-revoked` and `queued-revocation-crash-atomicity`.
`router2_peer atomicity` installs the busy WAMR counter, holds a real native
step (unresolved attempt) and queues ticketed and ticketless `manage.write`
frames behind it over the raw trusted-local transport. An operator handle (a
second `Authority` on the same SQLite file) then acts; every expectation comes
from `generate_router2_atomicity_cases.py` and is compared against the ORIGINAL
framed-CBOR WAL before any reopen or repair.

Rules proven (spec/hub-protocol.md): a ticket ending cancels its exact
(actor, ticket) unapplied writes; every other revocation fails them
`permission_denied`; nothing is applied for a revoked scope; other scopes keep
their own custody.

- `ticket-end`: the exact ticket tombstone is durable, the operator action alone
  appends nothing to the WAL, and after the guest's real wall-budget failure the
  driver publishes the ticketed write as `cancelled` (original scope retained,
  never `failed`) while the ticketless sibling applies once as a staged boundary
  change. Ended-ticket retry is `permission_denied` with no WAL change; the
  ticketless actor reading the ticketed operation id gets `not_found`.
- `grant-revoked`: a durable higher-generation `manage.write` grant tombstone with
  the ticket NOT ended fails the queued write `permission_denied`, no tombstone,
  no file effect. This pins that cancellation is ticket-specific.
- `crash-atomicity`: the peer process is killed with SIGKILL after the ticket
  tombstone is durable and before any receipt publication. Original-WAL bytes
  still hold the queued custody and unresolved native fence. A reopened receiver
  keeps unknown guest attempts fenced (`receiver_pending` never re-selects them),
  so it invents no receipt, applies nothing and appends nothing across several
  driver ticks; a second reopen is idempotent. Cancellation publication itself is
  proven by the live `ticket-end` case. A crash *during* publication is not exercised: the crash case proves crash-durability of queued custody, the ticket tombstone and fence persistence, while cancellation publication is proven only by the live `ticket-end` case.

The production fix this proof required: a queued ticketed write whose exact
ticket had ended previously became `failed/permission_denied` on both hubs. The
denial path now consults `Authority::ticket_terminal_cleanup`, which cancels with
the original-scope receiver primitive only for a tombstoned exact ticket and
grants nothing. Not a Kernel sender-relay, daemon-restart or mock-engine
qualification. The two remaining pending groups are unchanged.

## Saturated-stream control fairness

`saturated-stream-control-fairness` is implemented by two real-wire cases on both
`router2-reference` and `router2-mock` (zero skips): `saturated-bulk-control-fairness`
and `saturated-slot-sixteen-control-fairness`. `router2_saturation_peer` enrolls a
device over the encrypted QUIC session, then uses the router's trusted-local raw
connection to hold bulk streams open against the device-side production `Session`
scheduler (`coglet_proto::scheduler`, the spec/hub-protocol.md rule that fair
scheduling MUST service stop/cancel under bulk saturation). Every request frame,
scripted answer, hold/release schedule and expected handler order comes from
`generate_router2_saturation_cases.py`; no observed reply is an expectation.

- `bulk`: fifteen `manage.write` streams are held unresolved. The sixteenth bulk
  stream gets the exact retryable `resource_exhausted` error and never reaches the
  handler (operation ID not consumed). `hub.receipt`, `hub.cancel` and `hub.stop`
  are each serviced, with the peer checking every one completed while no held
  stream had retired. After release the byte-identical refused frame is admitted
  exactly once, all fifteen held replies are exact and the handler start order
  equals the independent inventory.
- `slot-sixteen`: fourteen held bulk streams plus one held control stream fill
  fifteen slots, so the bulk count (14) is below its cap yet the provisional
  sixteenth slot still refuses bulk, on retry too, while `hub.cancel` is serviced.
  Releasing only the slow control lets the identical bulk frame through once.

Mutation check: removing `hub.cancel` from `scheduler::is_control` fails all four
backend/case identities. Qualifies device-side stream admission over raw
trusted-local transport only; it does not qualify rate-limit windows, the
two-second unclassified-stream deadline, router-side (device-to-hub) saturation,
Kernel sender policy or DeviceHandler effects.

## Final promotion: protected publication lane and exit 0

No acceptance group is pending: `additional_pending` is `[]` and all 60 legacy
entries are `implemented`. The four remaining `manage.patch` entries and
`signed-patch-build-provenance-replay` are qualified by the five
`conformance/hub2-publication` cases, driven against both the reference hub and
`coglet-mock::hub` by `run_router2_publication.py`, which the full runner now
invokes after the hub2 suite (`--publication-evidence-dir` selects a fresh evidence
directory; default is a new temp dir):

| original identity | qualifying publication-lane case(s) |
| --- | --- |
| `git-push-activate` | `protected-initial-deploy` (signed `manage.patch` transfer, `hub.install`, `hub.start`, encrypted running status; removed `hub.git.push` is separately refused by the removed-method cases) |
| `publish-rewrite-record-and-replay` | `protected-initial-deploy` (original-device WAL step records acquired over encrypted `manage.read`, native `Runtime::replay`) |
| `publish-rewrite-substitution-rejected` | `protected-source-substitution`, `protected-output-pin-substitution` |
| `publish-rewrite-failure-no-promotion` | `protected-rewrite-failure`, `protected-gate-failure` |
| `signed-patch-build-provenance-replay` | `protected-initial-deploy` |

Accounting: publication-lane identities may back several original identities and
are validated against `conformance/hub2-publication/` (every actual case must be
referenced, every reference must exist); hub2 identities stay unique against
`conformance/hub2/`. The runner exits **0** only when the hub2 suite and the
publication lane both pass on both backends with zero skips. `--no-publication`
leaves the gate INCOMPLETE (exit 2), never success.

Scope limits are unchanged: tool failure (rewrite/gate) is verified as the honest
queued/retry no-promotion outcome with unchanged durable state, not an invented
terminal error code. Trusted-local operator seam; not Kernel sender policy, daemon
crash recovery, or paired ARM replay. The publication lane needs GitHub access to
the pinned public qualification artifacts (`COGLET_R3_GITHUB_CLIENT`).