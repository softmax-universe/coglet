# Router 2.0 removed-method, version and authority refusal group

The shared router2 registry includes nine raw removed/version refusal cases against both
reference Kernel and MockHub. Reproduce inputs with
`python3 crates/coglet-mock/generate_router2_refusal_cases.py`; run them together
with the other current 2.0 cases using `run_router2_conformance.py`.

The raw peer does not call Session request validators or synthesize replies.
Each refusal must leave every user table in an independently reopened read-only
SQLite transaction unchanged. Cell types and exact bytes are retained. Explicit
positive controls are checked independently for exact peer, consumed invite hash,
grants and health metadata; they may not alter unrelated tables. This is a logical
SQLite observer, not a daemon crash test or byte-identical SQLite-file proof.

Three version cases prove obsolete-only 0.1/1.0 offers do not consume invitations,
no operation is admitted before negotiation, mixed 1.0+2.0 selects exactly 2.0,
and obsolete re-enrollment cannot downgrade an existing 2.0 connection. These
require canonical full failure objects and terminal EOF, not just matching a code.

Six removed-Git transport regressions send historical push/fetch requests (and
an explicitly constructed unknown `hub.git.refs` request) before and after
negotiation. They require the actual correlated, nonretryable
`invalid_argument` frame with canonical message and no extra fields, exact EOF,
no durable effect, followed by a real 2.0 positive control on the same link.
These well-framed removed methods are distinct from malformed framing, which
still requires reset1. The raw peer and neutral vectors do not normalize producer
errors or restore removed methods. Their success is part of this refusal group, not a
replacement for any original activation/publication acceptance case.

Thirteen additional runtime-facing cases use `router2_manage_peer` and the
actual `DeviceHandler` on each backend's enrolled encrypted connection. Frames
are written raw in the router-to-device direction, without client normalization.
The runtime responder `Session::with_clock` receives its own fixture clock:
exactly 1803513599 (one second before the independently pinned spec cutoff),
1803513600 (the cutoff), or unavailable. Setup uses a valid setup clock until
signed install is complete; then the selected alias clock is held for every
operation under test. DeviceHandler's separate authorization clock remains valid
at 1800000000, so unavailable alias time is not simulated authorization expiry.
These are trusted local fixture clocks, not JSON fields or requester clocks.

Before cutoff, `debug.read` discloses the independently expected exact committed
read under canonical grants, and `debug.write` followed by same-ID `manage.write`
proves one canonical original request/intent/scope/receipt and two audit records
(queued/applied), with no second WAL append. At cutoff and with missing Session
time, all four debug aliases require the actual canonical correlated nonretryable
`invalid_argument` frame and EOF, with no extra fields.
Every negative first proves canonical read admission, then verifies exact
original WAL bytes and every table in independently reopened read-only authority
and router SQLite snapshots. A fresh raw stream on the SAME connection must
still return the exact canonical read after the refusal, before clean peer EOF.
Three runtime-direction removed-Git cases apply that same observer/control.
No observer opens the WAL via production recovery before these comparisons.

Seventeen further cases extend that runtime direction:

- One scoped `debug.read` positive uses a genuinely provisioned actor+ticket.
- Fifteen before-cutoff denials cover wrong-actor, ended-ticket, missing-ticket
  and read-only-actor method isolation across read/write/pause/step (read-only
  `read` is deliberately not a denial). Every alias refusal is followed by the
  canonical spelling with the SAME operation ID and otherwise identical request,
  then an authorized canonical read on the same connection. All denials require
  exact non-disclosing `permission_denied` objects, no original WAL append, and
  unchanged independently reopened authority/router tables. All four canonical
  methods were actually granted before ending the fixture ticket;
  a read-only scope is not mislabelled as a revoked mutation grant.
- One native WAMR case sends `debug.pause` and `debug.step` before cutoff under
  canonical-only grants, then retries each with its same-ID canonical spelling.
  The responder Session time is explicitly 1803513599 after valid signed setup;
  the independent DeviceHandler authority clock remains 1800000000. The original
  replies must match exactly and both retries must preserve original WAL bytes.
  The neutral Python model and retired original-WAL reader require one real
  counter step, one canonical `runtime.manage_step` wake/journal/log, and exactly
  two canonical receiver operations with four queued/applied audit records.
  Counter execution is native; publication provenance remains synthetic setup.

Twelve additional `refusal-router-alias-*` vectors now exercise the ROUTER
responder's own Session clock on both listeners. A feature-gated trusted-local
MockHub constructor and equivalent reference adapter inject alias time independently
of the Kernel authority clock (still valid at 1800000000). Defaults keep using
system-clock Sessions. Each of read/write/pause/step is sent raw in the
DEVICE-to-router direction at 1803513599, at 1803513600, and with unavailable
time. Before cutoff the canonicalized alias reaches the normative wrong-direction
`permission_denied`; at cutoff/unavailable time it receives `invalid_argument`.
The SAME-ID canonical spelling then receives `permission_denied`, followed by a
successful health operation on the SAME connection. Each refusal requires the
whole canonical error object, terminal EOF and exact unchanged independently
reopened all-table SQLite snapshot. The health control's exact durable metadata
and final grants/enrollment are independently checked. These wrong-direction
cases intentionally do NOT claim authorized manage execution, grant-generation
or delegated-authority proof, WAL/native execution or Kernel sender dispatch.

Three further manage.read authority-lifetime controls run through the actual
DeviceHandler on both backends (`manage-read-expired-scope`,
`manage-read-stale-generation-scope`, `manage-read-revoked-grant`). Each denial
must be the non-disclosing `permission_denied`, followed by a successful actor
control read/status on the same link. Expired scope: genuinely provisioned with its
own expiry equal to the authority time. Stale generation: provisioned at
generation 6 against pinned 7. Revoked grant: a durable tombstone at generation 8
is committed through `Authority::revoke_grant_in` after install, with the live
handler refusing on its next check. Delegation revocation is covered by
`manage-read-revoked-delegation`: a durable `Authority::revoke_delegation` after install makes both a previously valid
scoped manage.read and the legitimate actor's hub.status `permission_denied` on the live link (every method
rides the runtime boundary's delegation check), with the WAL independently verified unchanged; a mutant without the
revocation fails on both backends. Both revocation fixtures now require a live
scoped read BEFORE revocation and exact all-table SQL/original WAL equality after it.

Wave 2b completes the finite `removed-method-and-version-refusal` group, now
mapped once in `additional_implemented` to 66 identities (132 backend products).
The 55 existing version/removed-name/dated-alias/authority identities are joined
by eleven independent controls:

- `authority-peer-grant-expired`: only the exact receiver manage.read peer grant
  expires at NOW+10; the actor scope and delegation remain live until NOW+1000.
  Signed setup and a real read precede advancing DeviceHandler's own trusted clock
  to the exact expiry. The same link still admits unexpired hub.status.
- `authority-peer-grant-generation`: after setup and a successful read, a trusted
  local IMMEDIATE transaction advances only the peer grant 7→8 through
  Authority::configure_grant_in. The pinned generation and scope remain 7;
  delegation generation remains 9. Read refuses; unaffected status still works.
- `authority-delegation-expired`: only the signed delegation expires at NOW+10;
  grants/scopes remain live. Setup and read succeed before the clock reaches expiry.
- `authority-delegation-generation`: after a successful installed read, an
  operator-approved coglet-key-signed successor delegation is durably replaced
  at generation 10; the live handler remains pinned at 9 and refuses disclosure.
- `authority-delegation-missing-method`: the valid signed delegation omits ONLY
  manage.read. All grants/scopes remain present, signed setup and hub.status work.
- `authority-clock-unavailable`: the independent DeviceHandler authorization
  clock becomes unavailable after a successful read. Session name-admission time
  remains independent; this is not an alias-clock test.
- `authority-delegation-{foreign-signer,router-signer,invalid-signature}`: raw
  hub.install envelopes retain correct hub/device/target/generation/method fields,
  but carry a mathematically valid proof from an unauthorized key, or a corrupt
  signature under the target key. Target-signed setup and same-link canonical
  read are positive controls. These require exact correlated nonretryable
  invalid_argument and EOF at receiving Session install-envelope validation;
  they are not mislabelled runtime grant or patch-signature refusals. Each also
  sends an extra-field malformed envelope, requiring actual code-1 reset with
  no bytes, no handler callback, and the same no-effect custody checks. A
  schema-valid bad proof also must not invoke the receiver handler. Initial live
  execution exposed Session treating such bad proofs as malformed resets;
  Session now classifies only closed schema-valid install proof failures into
  the existing bounded correlated invalid_argument refusal path. Unknown fields
  and malformed signature shape retain reset1; no authorization is added.
- `patch-{coglet-signer,foreign-signer}`: after genuine router-signed staging,
  a higher-generation patch has a mathematically valid signature under the
  coglet key or an unrelated key, over the exact frozen manage.patch preimage.
  Neither key is the authorized router signer: exact unauthenticated and EOF,
  no retained staging/receipt/watermark changes and no leftover uploads. An
  original applied receipt poll on the SAME link remains authorized. Independent
  OpenSSL tests verify both unauthorized signatures and reject the pinned key.

Every new manage authority case compares original WAL bytes and independently
reopened read-only ALL-table snapshots of both authority and router SQL after
each operation, with the baseline taken after intentional configuration changes.
Existing scope-expiry/stale-scope and grant/delegation tombstone cases now use the
same SQL/WAL no-effect checks. Whole-delegation/clock failures deliberately deny
all target methods; they retain pre-transition positives, not a fabricated
post-revocation target read. Patch signer cases compare all-table SQL after
valid staging, after refusal, and after the unchanged original receipt control.

Current debug.* names are temporary dated aliases, not unconditionally removed
methods. These raw accepted-connection receiver controls do not qualify Kernel
sender-policy dispatch, publication replay, crash atomicity or native execution.
Manage setup uses synthetic code/provenance and a synthetic state producer;
the separately identified native alias case retains its existing native proof.
The remaining seven legacy/group acceptance obligations are unchanged.

Neither this tranche nor a passing implemented subset closes whole-card
acceptance; the runner continues to return INCOMPLETE while any group is pending.

Wave 2a: all-method positive relay and exact grants
-------------------------------------------------

Ten `sender-*` cases map to `all-method-positive-relay-and-exact-grants` in
`additional_implemented`. They consume production sender APIs, not raw receiver
vectors relabelled as sender proof:

- `sender-write-receipt-retry`, `sender-inbox-receipt-retry`: Service::send_client
  admits actual DeviceHandler mutations, original-ID receipt polling and retry.
  Neutral Python models pin all original receiver WAL files/intents/audit/wakes;
  receipt and retry must leave the original WAL byte-identical.
- `sender-ticketed-write-receipt`, `sender-ticketed-inbox-receipt`: the same
  production path with an explicit hub client actor and ticket. No absent-ticket
  union or borrowed router scope. A coglet actor is not a positive mutation
  control: the runtime boundary requires an authenticated hub actor for these
  methods. This distinction is preserved rather than normalizing a refusal.
- `sender-native-pause-step-receipt`: actual production pause/step and original
  receipt through DeviceHandler into native WAMR counter execution, with strict
  independent original-WAL counter/log/journal/receiver custody proof.
- `sender-native-inbox-cancel`: actual production sender queued inbox/cancel
  during a real bounded native attempt; independently checked original custody
  and immutable original cancellation through native completion and receiver
  reopen. A separately mapped/granted foreign actor is locally denied with no
  receiver callback, WAL append or authority/router SQL change.
- `sender-native-observe-read-tail`: existing production local-2 observation
  Service attached to the selected enrolled Session reads real native counter
  data and tails the exact ordered log stream. Local-2 replies remain local-2,
  never fabricated hub replies. Exact-path denial has no receiver callback;
  every observation preserves original receiver WAL bytes. Independent read-only
  versus tail-only mappings, exact paths, UID/device/target isolation, exact
  peer-grant and actor-scope removal and generation mismatches require typed
  local rejection and unchanged callback trace, WAL and all router SQL tables.
- `sender-lifecycle-deploy-stop-status`: actual local-1 Unix operator drives the
  production Builder/Executor deploy saga, then status, stop and stopped status.
  Every actual receiver callback must equal one of eight independently derived
  saga children with exact ID/actor/target and authenticated endpoint identities.
  Independent signed-transfer SQL, retained operator custody and checksum-chained
  original WAL bind the installed code, running-to-stopped lifecycle and zero
  guest steps. Its integer-WAT build profile is DEV-only, not protected R3 or
  publication/replay qualification. Missing exact sender grants are tested before
  build/I/O, permitting only the failed local saga receipt/audit custody.
- `sender-action-semantic-relay`, `sender-action-ticketed-semantic-relay`:
  production Kernel prepare/dispatch preserves the neutral action, actor and
  ticket absence or exact ticket into the actual DeviceHandler. The authenticated
  Unix socket adapter is the real Rust SDK Surface with SemanticBackend, not a
  hand-written acceptance/outcome responder. Independent semantic state must
  contain the requested expression, intensity and duration. The original runtime
  outcome must traverse DeviceHandler's production durable event relay into the
  router's original SQL. Cached original-ID sending creates no second receiver
  WAL append. Strict original framed-CBOR/checksum/chain parsing binds the exact
  incoming request, authority generations, adapter dispatch/accept/outcome,
  original receipt and event cursor; corrupt cloned custody must fail the oracle.
  Read-only SQL separately binds original intent, request, attempted bit, reply
  and terminal event. Sender actor/ticket/capability/target controls return typed
  local errors with no callback, original WAL/SQL or semantic-state change. A
  receiver-only exact hub.actions grant withdrawal leaves sender authority live,
  requires a real callback and canonical permission_denied, and changes neither
  original receiver WAL/authority SQL nor semantic state. The SDK's test-local
  clock is fixed; sender deadlines use the fresh receiving-runtime clock.

The write/inbox peers isolate local sender denials (missing/foreign actor,
wrong or omitted ticket, independent method mapping across all six client
methods including receipt/cancel, foreign UID and target) from real receiver-only
grant revocation. Local typed API errors are checked as errors, never converted
into manufactured wire failure frames. Receiver-only refusal requires an actual
callback and the complete canonical permission_denied frame while sender grants
remain live. Ticketed cases additionally end the real sender ticket and require
local refusal with unchanged independently reopened SQL/WAL and callback trace.
Read-only SQL observers separately require exact original sender delivery rows,
UID, intent, attempted state, actor and optional ticket; receipts create no rows.

Each of the six client methods additionally withdraws only its exact sender
peer grant and then its exact actor/ticket scope while mappings and neighboring
authority stay live. Baselines follow each trusted-local withdrawal; the typed
Authority PermissionDenied must leave all SQL, original WAL and callback trace
unchanged (policy refusals separately require local Denied). Exact SQL
values are restored before the unchanged positive request. Receipt/cancel controls
require an actually admitted same-UID/target/actor/ticket original, so absent
ownership cannot mask a grant refusal. Cancellation withdrawal controls run after
the native writer retires, not across its timed completion. Actions withdraw only the exact
sender hub.actions peer grant before preparation, with unchanged SQL/WAL/semantic
state and no callback. Lifecycle and observation have their own exact-method
withdrawal controls described above.

The canonical 2.0 method mapping is complete: lifecycle covers install/start/stop/
status/patch; client senders cover write/pause/step/inbox/receipt/cancel; local-2
covers read/tail_log; semantic actions cover actions and the production events
relay. Existing legacy-mapped enrollment, health and event cases supply the
device-to-router direction with real Sessions, enrollment/relay binding and
independent SQL observers. Those identities remain in their original mapping,
not duplicated into this group. Presence (2.1) and realtime_token (2.2) are not
part of this canonical 2.0 group.

Raw lifecycle setup in other peers, independent raw read/status controls,
synthetic manage-state provenance and native hold setup remain explicitly
distinct from the production lifecycle sender case. The action cases qualify finite semantic
adapter admission and relay, not hardware effects. This group qualifies its
finite dual-listener relay/exact-authority matrix, not publication replay,
sender crash or daemon restart. The other pending obligations are unchanged;
the overall runner still returns INCOMPLETE until those separate groups pass.

## Queued revocation and crash atomicity

`queued-revocation-and-crash-atomicity` is implemented by three real-wire cases
on both `router2-reference` and `router2-mock` (zero skips): `queued-revocation-ticket-end`,
`queued-revocation-grant-revoked` and `queued-revocation-crash-atomicity`.
`router2_atomicity_peer` installs the busy WAMR counter, holds a real native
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
