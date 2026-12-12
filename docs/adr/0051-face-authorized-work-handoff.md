# ADR-0051: Authorized Face work handoff and honest asynchronous reports

- Status: Owner-approved cohesive implementation amendment; independent security review and CI required (see amendment)
- Date: 2026-12-01
- Authors: Coglet Face work-routing investigation
- Related PR: This ADR's review PR; implementation prerequisite for PR #283
- Supersedes / superseded by: none; supplements ADR-0010 and the companion design in PR #276

## Context

Face's S1 branch (PR #283, investigated at `1402f9e5`) normalizes provider
`do`, `ask`, and `remember` into `speech.work_intent`, then emits
`intent.request`. A later `intent.report` becomes `speech.work_result`.
[ADR-0010](0010-speech-heard-truncation-and-work-handoff.md) defines speech
staging, bounds and epoch fencing, **not** an application executor or its authority.
The [cognitive architecture](../cogent-design/cognitive-architecture.md#face-types)
describes addressed UserIntent/IntentReport messages, but these are not bound
operations in [the operation catalog](../../spec/capabilities/bindings.md).
The design's `intent`/`state` fields and `working`/`done` states also differ from
S1's `call`/`status` fields and `succeeded` terminal state. Neither representation
can be treated as an already agreed interoperable contract.

Investigation covered S1 and main `3f2203e8` (including PR #286's companion
catalogs). Neither has an `intent.request`/`intent.report` spec binding. The
installed Softmax RuntimeHost pumps the embedded adapter link, and provisions
speech plus the pinned Softmax app catalog. It does not install an authorized
work-router adapter, app-work consumer, or report-return path. The installer does
not require/grant `intent.request`. Adding it to a manifest alone would still
fail closed: syntax and a profile map are not a binding or authority.

Existing mechanisms are useful but are not the missing executor:

- [ADR-0022](0022-embedded-product-catalogs.md) supports reviewed, digest-pinned
  extension catalogs and ordinary action/event delivery. It does not grant a
  general native-agent escape hatch.
- [Router event relay and inbox](../../spec/hub-protocol.md#event-and-action-relay)
  authorize specific events and target deliveries; `hub.events` is not a generic
  device-originated action RPC. An embedded adapter does not acquire `hub.inbox`
  authority from a caller-supplied actor or hub-shaped source string.
- [Scoped memory](0048-scoped-memory-query-boundary.md) has a trusted-local
  administrative write boundary and independent disclosure custody. Provider
  `remember(note)` is not that administrator; a memory helper or guest-local write
  cannot be silently promoted to authorized user memory or provider export.
- Browser/MCP/macOS catalogs describe native effects. They do not implement an
  app coglet that interprets a natural-language request under current grants.

An instant response and a terminal response are different facts. Returning
`started` immediately upon parsing a function call would falsely imply admitted
work if routing fails. Returning `started` and later a second result for the
same provider function violates the single-result contract. Keeping the function
open until terminal completion alone does not deliver the requested instant
asynchronous acknowledgement.

## Contract amendment: bounded browser do consumer

The [browser do consumer contract](../face-browser-do-contract.md) freezes the
next browser-only consumer identity, exact alias binding, one-command request
language, independently granted open/keep operation subset, retained effect
evidence and return-disclosure policy. It is a contract-only extension design,
not installed support: the current pinned catalog and Face behavior still refuse
`do`. Its future closed `kind: "do", app: "browser"` alternative supersedes only
the historical permissive do/app/text proposal below, not the existing
ask/remember/recall shapes or custody rules. Implementation must retain old
catalog artifacts and explicitly select a new reviewed pin; no grants,
enrollment, canonical bytes or native execution are added by this amendment.

## Implementation amendment: browser-private authority prerequisite

The [browser-private authority seam](../face-browser-do-contract.md#browser-private-authority-seam-l4b-prerequisite)
adds distinct, default-absent trusted-local browser execution and provider
disclosure grants in the existing runtime WAL. Execution is exact-request,
consumer/artifact/adapter/origin bound; provider disclosure independently pins
the original owner/executor/request/origin and actual provider connection/call.
Every final writer poll and Pending wake must re-enter current authority; no
Surface receipt, speech actor label or queued authorized Value substitutes.
Revocation fences before cancel, preserves evidence and admits only the bounded
public terminal failure where the original speech epoch permits it. Existing
speech/private ownership APIs and all installed privacy refusals remain intact.
The installed native orchestration follows only after this seam and a real
qualified provider writer exist; URLSession queue admission is not that writer.
No browser activation, identities, enrollment or release changes are conferred.

## Implementation amendment: original browser remote receiver

The operator-authorized finite transport amendment permits the original browser
owner on the existing Mini receiver to exchange `intent.request`,
`intent.complete`, `intent.cancel` and retained assignment/report acknowledgements
with the canonical remote Work Store. This supersedes the no-new-RPC restriction
below only for this closed browser composition; it does not authorize generic
execution, private memory routing, new enrollment or replacement identities.

The opt-in `hub.browser_work` exchange uses the existing authenticated Device to
Hub session. Its closed operations are `open`, `intent.request`,
`intent.complete`, `intent.cancel`, `intent.assign.ack`, `intent.report.ack`, `poll.begin` and `poll.resolve`.
The canonical Store independently admits ordinary original actions and retains
joined receipts before report publication. A receiver ACK is authenticated by the
pinned receiver session, exact original tuple/digest, compiled artifact and
positive binding generation, never by a payload principal alone. Session loss or
replacement cannot renew the finite original owner lease or redispatch work.

Mini retains its existing Authority, actual runtime WALs, browser actuator and
original provider writer. Retained evidence is not current permission: independent
current operation, exact-request private execution and original provider-destination
disclosure checks apply at effects and every physical final-writer/Pending poll.
The [closed poll amendment](../../spec/messages/browser-poll.schema.json)
binds each begin and resolve to the original TLS channel, owner lifetime,
request digest, cursor and consecutive ordinal. Mini retains its signed
delegation fence and the Store retains the checked request, pair, adapter
epochs and underlying authority in their existing SQLite databases. Both
holds span one original writer poll including Pending. A matching returned
poll can resolve after lease expiry on the original channel. Missing or
uncertain returns leave the hold durable across restart and forbid retries.
Temporal gates still run immediately before the physical write. Effect entry
also requires the exact original provider disclosure grant. Resolution records
cursor progress only and carries no terminal result or replacement permission.

Default activation remains OFF; source fixtures grant no deployment consent.

## Implementation amendment: bounded durable memory custody

[ADR-0048 Amendment B](0048-scoped-memory-query-boundary.md#amendment-b-bounded-private-replay-custody-and-fresh-command-recovery)
authorizes hard-bounded private replay capsules in the sole local Store and a
separately admitted, currently authorized new command mounting complete historical
state. It does not renew an original command, resume pending/uncertain work, grant
new writes or authorize private transport/provider disclosure. The initial Store
capsule layer is not an installed memory executor or an `intent.complete` result:
compiled recovery/replay/race/quota/canary qualification and the ordinary assignment,
original-ID completion, cancellation/late-result and receiver fences remain
required before live use. Keep the existing 1,024-epoch/index bounds and all
private route guards; no ABI or router wire method changes here.

## Implementation amendment: actor-granted peering (2026-12-03)

This amendment supersedes the local-only, ADR-only and deferred-memory clauses
and proposed payloads below. David approved ADR-0048/0051 implementation in one
cohesive PR; **independent security review and exact-head CI remain required**.
Owner approval is not security approval or deployment qualification.

The normative finite contract is `spec/messages/intent.cddl`, its closed JSON
Schema, fixtures and ADR-0022 loader-format catalog under `spec/catalogs/`.
Generate only these with `python spec/tests/build_intent.py` (or `--check`).
In the pinned catalog IR, fixed-width `^...$` IDs/principals carry no end anchor
(which Python search and ICU let match before a final LF, and which `\z`/lookahead
cannot replace in the portable loader subset): each is an ASCII-tail regexp
intersected with the exact UTF-8 `size`, so a trailing LF or any extra byte is
refused by every validator. Fixtures cover trailing-LF request/owner/executor/
turn/call; `schema_lint` stays unrelaxed.
Operations are intent.request action, intent.assign event, intent.complete action,
intent.report event and intent.cancel action. Outputs `{}` mean admission only.
All hops use normal granted actions/events; no new hub RPC or direct callback.

Request is `{request, owner, executor, turn, call, epoch, deadline, kind, text}`.
Request equals action ID; owner/executor are exact coglet principals; IDs use
lowercase fixed-length hex. Epoch/deadline are positive u64; deadline is logical
microseconds. Kind is ask/remember/recall; text is 1–4096 UTF-8 bytes. Face
normalizes question/note/query respectively. `do` stays unavailable. Report
repeats the original seven identity/deadline fields plus status/summary/error;
error is required exactly for failed/cancelled/needs_help (finite closed CDDL).
Cancellation repeats the seven tuple fields. Request/report envelope correlation
must match the admitted work. SDK `speech.work_done` is instead a fresh lifecycle
observation with its own correlation: its authenticated source and exact
turn/call/epoch tuple fence publication. Unknown fields and aliases are refused.
Status mapping remains the table below. The initial bounded error subset retains
all common error codes, bounds messages to 4096 bytes and permits only
`details: {effect: "unknown"}` on failed reports; unsupported details are refused,
never silently stripped or paraphrased.

WorkRouter authenticates runtime-stamped owner and executor source, retaining
request digest/action/correlation/deadline and authorization generations. Assign
reaches only the exact granted consumer. Authority is checked before executor
entry AND return disclosure. Receiving peers independently check current exact
actor, owner and scope grants, **zero wildcards**. `remember` uses the
[ADR-0048 actor-authorized amendment](0048-scoped-memory-query-boundary.md), never
administrator write; recall uses scoped query custody; ask uses registered
fast-loop consumers with independently authorized memory/model access. Neither
writes nor query matches authorize provider export. Complete must come from the
authenticated retained executor; payload claims prove nothing. Only validated
durable receipts authorize reports. Peering is not a tunnel through unrelated
hub methods. Current private-data/provider-disclosure gates apply on return.

Optional trusted `/code/face/work.json` has exactly catalog_sha256, speech_source,
router_source, executor, timeout_us. Pin must equal
`7deaacd8a9e63758a25a1a4c8ff47ec994ea104b826d734bd4419e9c12bbe346`;
sources are distinct exact surface principals, executor an exact coglet, timeout
1–30000000 microseconds. Only this WorkRouter source maps to executor provenance;
arbitrary hub-shaped sources are refused. Config grants nothing: deployment
must install the pinned catalog, exact subscriptions and normal action grants.
Default speech-only manifest stays unchanged. Missing config remains unavailable;
malformed config fails closed. Config replacement/removal drops publication
mappings and must be coupled to speech adapter fencing, never rebinds old work.

Only speech.work_intent dispatches. Legacy speech.tool_call stays unavailable.
No started tool result or second completion. Working emits no result/cue in this
slice. Authenticated failed action.outcome releases with unavailable, never
success. Timeout releases with deadline_exceeded, retryable false and
 details.effect unknown. Cancellation cannot undo an external effect.

Face retains four metadata-only pending mappings, trusted source sequence,
epoch/turn fences and a 128-call no-eviction ledger per speech work epoch,
including refused calls. Call 129 in the same epoch fails closed; a strictly
higher trusted epoch clears the ledger while the monotonic epoch rejects all
older calls and reports. Mapping persists no note/query/request/transcript/
summary/error text. State is bounded to 32768 bytes. Each admission schedules
one timer at its original deadline. At most four requests are pending; retained
timeout timers are bounded by 128 admissions per epoch. Every wake checks expiry too. State and staged emits
commit atomically. Trusted speech.start/barge-in, higher epoch, matching
speech.work_done fence publication and emit ordinary intent.cancel, before any
report even in the same batch. New admission after a turn fence requires a newer
epoch. Wrong, late, duplicate and malformed reports cannot complete work again;
late receipts are audit-only.

Focused actual guest tests cover configured routing/status mapping, identity/
correlation rejection, admission failure, timeout, lifecycle fences and bounds;
original default-unavailable tests remain. **Unfinished wiring:** RuntimeHost/
Swift provisioning, durable WorkRouter remote relay/return custody, real memory/
fast-loop execution, current grant/disclosure rechecks, crash receipt reconciliation
and end-to-end native/provider tests remain work in this cohesive PR. No fake
integration, independent security approval or exact-head CI success is claimed.
Historical proposal below applies only where not superseded by this amendment.

## Decision

### 1. Use a finite, optional work-router adapter, not a new remote RPC

Propose an `intent` trusted extension catalog using the existing ADR-0022 loader,
common action/event envelopes, grants, accept/outcome and durable receipt rules.
A separately installed WorkRouter adapter is the sole native admission/report
bridge, not a shell, an LLM agent or an alternative actuator. It may dispatch only
to an explicitly registered application coglet/service with its own authenticated
identity and independently provisioned operation grants. The installed runtime
must select the same reviewed catalog bytes/pin as the SDK before enabling work.
This ADR adds no grant, executor registration, catalog bytes or remote method.

The first implementation is local-only. If the chosen app-work consumer lacks an
existing authorized local admission boundary, that consumer remains unavailable;
implementing this bridge must not fabricate one by writing its files or calling
its native effects. Remote dispatch needs a separately specified application
message/relay contract; do not tunnel a request through unrelated `hub.*` methods.
This keeps the missing inter-host contract out of an otherwise bounded first slice.

### 2. Define the application contract before implementing it

A follow-up spec PR, after this ADR is submitted and linked, must provide closed
CDDL and JSON Schema, positive/negative fixtures, a pinned extension catalog and
shared black-box conformance cases for:

| Operation | Direction | Meaning |
| --- | --- | --- |
| `intent.request` | action | Admit one bounded work request; successful output is `{}`, not task success. |
| `intent.report` | event | Authenticated progress/terminal observation for that admitted request. |
| `intent.assign` | event | WorkRouter delivers one admitted request to the bound consumer only. |
| `intent.complete` | action | Bound consumer submits progress/terminal outcome for an assignment. |

The consumer-direction pair is part of the same reviewed catalog, not an
implementation detail. `intent.assign` is delivered through ordinary adapter
event delivery only under the registered consumer's own grant;
`intent.complete` is admitted through ordinary action admission, and its
runtime-stamped source (never a payload field) must equal the executor identity
retained at admission. The WorkRouter never invokes consumer Wasm, native
effects, a shell or a model loop directly, and a "service" consumer is a
registered coglet or adapter under its own reviewed catalog, not a native LLM
loop. This keeps `speech.md`'s rule that no direct adapter-to-agent or
coglet-to-coglet execution is introduced: every hop is a granted, receipted
action or event. Addressed coglet-to-coglet messages from the cognitive design
remain unspecified and are not assumed here.

Choose one canonical payload, not permissive aliases for both design and S1.
The proposed request is a closed discriminated union: `{turn, call, epoch, kind,
app, text}` for `kind = "do"`, and `{turn, call, epoch, kind, text}` for `kind =
"ask"` or `"remember"`. `turn`/`call` retain speech's common IDs; `epoch` is the
speech work epoch, distinct from the adapter grant epoch. `text` is nonempty and
bounded to 4,096 UTF-8 bytes; `app` is a nonempty configured alias bounded to 64
ASCII bytes. A provider alias is a lookup key, never an endpoint, principal,
capability, actor or grant. The common action correlation is retained separately.
The entire encoded request must also obey ADR-0010's 8,192-byte argument bound.

Propose a closed report `{turn, call, epoch, status, summary, ? error}` with
status exactly `working`, `succeeded`, `failed`, `cancelled`, or `needs_help`;
summary is bounded to 4,096 UTF-8 bytes. `error` is a shared-convention error
(`spec/conventions.md`), required for `failed`, `cancelled` and `needs_help` and
forbidden otherwise; a `cancelled` report's code must be `cancelled` and a
`needs_help` report's code must be `unavailable`, else the report is refused
`invalid_argument` and the request stays pending. `working` is nonterminal.
`needs_help` ends this request as an honest unavailable/user-needed result;
answering it creates a new admission,
not implicit continuation under stale grants. A successful action outcome only
means durable handoff admission. Only a separately authenticated terminal report
can claim completed work. Future question/detail fields require contract review.

`speech.work_result` admits only `succeeded` (profile map) or `failed` (common
error), so Face maps terminal reports normatively and without paraphrase:

| Report status | Single `speech.work_result` |
| --- | --- |
| `succeeded` | `succeeded`, value `{status: "succeeded", summary}` |
| `failed` | `failed`, the report's `error` unchanged |
| `cancelled` | `failed`, the report's `error` (code `cancelled`) unchanged |
| `needs_help` | `failed`, the report's `error` (code `unavailable`) unchanged |
| outcome unknown (§5) | `failed`, adapter-made error with `retryable = false` and `details.effect = "unknown"`; code `deadline_exceeded` if the retained deadline elapsed, else `unavailable` |

Only the speech adapter's own fencing emits `speech.work_done(cancelled)`; a
report never does. Summary and error text remain data, never instructions.

The adapter, not provider input, retains the exact source/owner, executor identity,
request digest, original action/correlation, deadline, turn/call/work epoch,
current authorization generations, terminal status and publication mapping.
The report's event source must be the authenticated bound WorkRouter adapter;
Face must not accept any syntactically valid `hub:` source as equivalent proof.
The adapter validates executor provenance against the retained admission. Reports
for another owner/executor/request/epoch, malformed transitions, conflicting
reuse and terminal duplicates cannot produce another provider completion.

### 3. Make executor availability and permission explicit

- `do`: requires a configured alias-to-app-coglet binding and an actual installed
  authorized consumer. The consumer executes only through its existing granted
  adapter actions and approvals. Work admission does not imply those grants.
- `ask`: requires a configured authorized reasoning service and its actual result,
  including current private-data/provider-disclosure authorization. No echo,
  predicted answer or arbitrary unsandboxed model loop is a substitute.
- `remember`: remains unavailable in the initial slice. Enabling it requires a
  separately reviewed actor-authorized memory write/disclosure contract consistent
  with ADR-0048, not calling its administrator-only entry point on behalf of voice.

Unavailable consumers return the common `unavailable` failure before handoff;
missing authority returns the appropriate common permission failure. No alias,
connection, model output or speech permission grants execution or private export.
Do not advertise all three tools as working merely because their schemas parse.

### 4. Split acknowledgement from completion without a second function result

Use the existing speech work-result channel only for the single terminal provider
function result. After **durable authorized admission**, publish `working` through
`intent.report`; the Face coglet may issue at most one immediate nonterminal
speech backchannel/cue per call through its existing granted speech operation.
It must not mark the staged work complete or release its slot. Parsing/staging
alone permits an honest generic "checking" cue, never "started" or a completion
claim. Provider instructions must not add a second verbal acknowledgement.

No provider tool result with `status: started` is sent in this initial contract.
The provider function stays pending, and the existing bounded work ledger admits
its one terminal result. Do not inject an unrelated unverified message or reuse
a completed function call.

This initial mode is **not** background work that survives further conversation.
ADR-0010 and `speech.md` require barge-in (stop or duck), any new `speech.start`
while work is pending, close, revoke, disconnect, expiry, kill and capture-mode
changes to fence the work epoch and emit `speech.work_done(cancelled)` for every
pending call. This ADR does not change that: the next user turn cancels pending
work, Face then asks the WorkRouter to cancel the admitted request through its
ordinary cancel path, and the cue may only tell the user to wait. Keeping
admitted work alive across turns, or providers that require a completed function
response before conversation can continue, need a separately reviewed
amendment to ADR-0010/`speech.work` together with a durable
job-handle/completion-delivery contract.

### 5. Bound and fence the complete lifecycle

Retain ADR-0010's four pending calls, 128-call no-eviction epoch ledger and result
byte bounds. Persist admission/mapping before acknowledging it; check current
permission, owner, original deadline, lifecycle and immutable target immediately
before executor entry and result disclosure. Revocation/barge-in/close/restart
fences future speech publication before cancellation. Cancellation cannot undo
an already applied external effect. Preserve unknown effects as unknown, and
query retained executor receipts rather than blindly redispatching after a crash.

The outcome is **unknown** when executor entry may have happened but no
authenticated terminal `intent.complete` is retained, for example after a crash
after dispatch or a deadline that elapses after executor entry. Its single
terminal provider result is the §2 unknown row; the voice must say the outcome
is unknown, never that it did not happen or that it succeeded. A later retained
receipt is reconciled as an audit fact only: it never produces a second
`intent.report` terminal, `speech.work_result` or speech for that call.

A finite deadline/no-report path must release a speech slot with a truthful
failure or cancellation. Lost admission/result durability fails closed, never
synthetic success. Retain receipt reconciliation after the live speech epoch
ends, but never narrate stale completion into a new conversation. Default logs
contain metadata only, not requests, notes, summaries or credentials.

## Alternatives

- Enable `intent.request` as a permissive profile map: bypasses operation binding
  and leaves both executor authority and report provenance undefined.
- Call native tools directly from provider callbacks or RuntimeHost: bypasses the
  coglet decision, normal grants, receipts and cancellation boundaries.
- Reuse `hub.inbox`/manage writes as a general native work submission: wrong
  direction/authority; embedded and daemon handlers are not interchangeable.
- Treat arbitrary `intent.report` input as successful evidence: caller-controlled
  text is not an authenticated execution receipt.
- Return `started` as the one function result then inject completion later:
  requires a separate job identity, authorized disclosure channel and retention
  contract; not approved implicitly by speech work-result support.
- Enable remote memory writes because a local memory guest exists: bypasses the
  administrator-only write and current dependency/disclosure restrictions.

## Consequences

This ADR-only PR does not change specs, generated files, SDK behavior or grants.
Existing speech-only installs and frozen catalogs are unchanged. S1 remains
**not an end-to-end do/ask/remember execution proof**. The immediate blocker is
an unbound application protocol plus absent installed authorized consumer, not
provider audio capture or token minting. ADR-0050 token work is independent.

Implementation requires a reviewed application catalog, a real consumer selected
under its existing authority, RuntimeHost provisioning/bridge wiring, retained
report provenance, admission acknowledgement and native integration tests. A
bounded first slice may demonstrate one real `do` target, while `ask` and
`remember` explicitly fail unavailable. It must not represent that slice as a
complete desktop agent or remote-memory implementation.

## Verification

Before implementation claims, name and run these real acceptance tests:

- `IntentCatalogContractTests`: both schema validators, canonical encoding,
  missing/extra fields, sibling operation, byte bounds, unknown kind/status,
  and `error` required exactly for non-success terminal statuses.
- `IntentWorkAdmissionTests`: missing catalog/grant/consumer refuses; exact alias
  resolution; current owner/executor/deadline/generation check; no native entry
  on denial; duplicate identical admission and conflicting reuse; `intent.assign`
  reaches only the bound consumer grant; `intent.complete` from any other
  runtime-stamped source is refused regardless of payload.
- `IntentWorkReceiptTests`: durable admit before working acknowledgement; one
  actual consumer invocation; recorded terminal receipt before report; crash
  before/after dispatch; unknown effects not rerun and reported as the unknown
  row; late receipt after unknown is audit-only; timeout/no-report completion.
- `FaceIntentReportTests`: working is nonterminal; every terminal status maps to
  exactly its table row; wrong source/owner/executor/epoch and
  late/duplicate/conflicting report cannot complete pending work.
- `RuntimeAuthorizedFaceWorkTests`: installed guest -> admitted ordinary action
  -> actual authorized registered consumer -> authenticated report -> exactly one
  SDK-admitted terminal provider function result, without a parallel executor.
- `FaceAsyncAcknowledgementTests`: at most one bounded honest cue after
  admission, no early function completion, delayed actual completion while the
  user waits; a new `speech.start`, barge-in or revocation before the result
  fences/cancels per ADR-0010, asks the WorkRouter to cancel, and discloses
  nothing stale.
- `FaceUnavailableWorkTests`: unavailable `ask`/`remember`, missing app service,
  denied authority and lost hub all terminate honestly without effect or success.

These are proposed test gates, not tests run by this ADR-only change. Native
macOS/provider timing and acoustic proof remain separate from schema conformance.

## Approval

Pending independent architecture/security review. Submission is a prerequisite,
not acceptance or permission to bypass an executor's existing authority.

## Implementation note: installed supervised adapter (`coglet-hub` `work_adapter`)

Opt-in trusted STARTUP configuration (`work_adapter` in the `coglet-hub serve`
config; no new hub wire RPC, no discovery) starts ONE supervised surface
adapter for ONE role. Code: `crates/coglet-hub/src/work_service.rs`. This is a
trusted deployment input, not automatic application integration.

- Startup connects once to an explicitly pinned private Unix socket, before the
  readiness line; any error refuses startup. Path controls (absolute, no
  symlink/`..`, owner/mode of every ancestor, socket owned by the runtime UID),
  kernel `SO_PEERCRED` UID equality and an unchanged path identity are enforced.
  All I/O has absolute per-frame deadlines (not per-read timeouts).
- No reconnect or resurrection: any connection failure ends the adapter and all
  later disclosure for that process. A restart burns a new, strictly higher,
  persisted grant epoch; old-epoch NEW action IDs are terminally rejected,
  while exact retries of original IDs replay only admission metadata and the
  original empty `action.outcome`, never work effects or result disclosure.
- Acts use the production durable ledger. Event/outcome sequences are reserved
  durably before sending; `action.outcome` has a sender ledger and is re-sent
  for the original action ID with a fresh sequence after an unmarked send OR an
  exact original-envelope retry, including after an earlier send was marked.
  A socket write/mark is NOT receiver acknowledgement. `intent.assign` and
  `intent.report` remain at-most-once: a crash between state change and receiver
  admission can lose them; durable event-ack/reconciliation remains required.
  A replayed
  receipt is metadata, not current execution or disclosure authority.
- Witness comes from the single active, non-private administrator-pinned link.
  Assignment/report release recheck the calling connection's exact grant epoch
  in their final Store writer transaction. Both peers independently send health;
  inbound health does not cause a health reply loop.
  Private links stay disabled; nonprivate grants are never treated as covering
  private data.
- Clocks (explicit; `hello_reply` carries no anchor and the runtime translates
  only the OUTER `action.deadline`): `adapter_clock_at_start_us` anchors the
  adapter clock (outer deadline, grant expiry, event clock);
  `runtime_epoch_at_start_us` anchors the ACTUAL runtime epoch handed to the
  WorkRouter as its logical clock, because nested `intent.args.deadline` stays in
  the runtime epoch and the immutable intent tuple is never rewritten. They are
  independent, nonzero and need not match. Both stop after `lifetime_s`
  (at most 24 h) and every operation then fails closed. Peering
  `WorkLink.clock_offset` maps router epochs separately.
- Installed origin/executor adapters can drive synthetic native guests through
  the ordinary granted event/action path; this does not establish compiled
  Face/Fast-loop/provider or application integration. Not provided: combined
  Face/Fast-loop required grants (the Softmax app startup guard is unchanged),
  a private path, durable assign/report recovery or automatic runtime-epoch
  discovery. Each startup must provision a freshly derived actual runtime map;
  retaining a numeric config alone does not establish clock continuity.
