# ADR-0051: Authorized Face work handoff and honest asynchronous reports

- Status: Proposed (ADR only; no execution authority or implementation qualification)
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

Choose one canonical payload, not permissive aliases for both design and S1.
The proposed request is a closed discriminated union: `{turn, call, epoch, kind,
app, text}` for `kind = "do"`, and `{turn, call, epoch, kind, text}` for `kind =
"ask"` or `"remember"`. `turn`/`call` retain speech's common IDs; `epoch` is the
speech work epoch, distinct from the adapter grant epoch. `text` is nonempty and
bounded to 4,096 UTF-8 bytes; `app` is a nonempty configured alias bounded to 64
ASCII bytes. A provider alias is a lookup key, never an endpoint, principal,
capability, actor or grant. The common action correlation is retained separately.
The entire encoded request must also obey ADR-0010's 8,192-byte argument bound.

Propose a closed report `{turn, call, epoch, status, summary}` with status exactly
`working`, `succeeded`, `failed`, `cancelled`, or `needs_help`; summary is bounded
to 4,096 UTF-8 bytes. `working` is nonterminal. `needs_help` ends this request as
an honest unavailable/user-needed result; answering it creates a new admission,
not implicit continuation under stale grants. A successful action outcome only
means durable handoff admission. Only a separately authenticated terminal report
can claim completed work. Future question/detail fields require contract review.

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
`intent.report`; Face may issue an immediate nonterminal speech backchannel/cue
through its existing granted speech operation. It must not mark the staged work
complete or release its slot. Parsing/staging alone permits an honest generic
"checking" cue, never "started" or a completion claim.

No provider tool result with `status: started` is sent in this initial contract.
The provider function stays pending, and the existing bounded work ledger admits
its one terminal result. The audio adapter must suppress any duplicate verbal
acknowledgement and disclose that asynchronous completion is still pending.
If a provider requires a completed function response before conversation can
continue, this initial mode is unsupported for that provider: a distinct durable
job-handle/completion-delivery protocol needs another reviewed contract. Do not
inject an unrelated unverified message or reuse a completed function call.

### 5. Bound and fence the complete lifecycle

Retain ADR-0010's four pending calls, 128-call no-eviction epoch ledger and result
byte bounds. Persist admission/mapping before acknowledging it; check current
permission, owner, original deadline, lifecycle and immutable target immediately
before executor entry and result disclosure. Revocation/barge-in/close/restart
fences future speech publication before cancellation. Cancellation cannot undo
an already applied external effect. Preserve unknown effects as unknown, and
query retained executor receipts rather than blindly redispatching after a crash.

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
  missing/extra fields, sibling operation, byte bounds and unknown kind/status.
- `IntentWorkAdmissionTests`: missing catalog/grant/consumer refuses; exact alias
  resolution; current owner/executor/deadline/generation check; no native entry
  on denial; duplicate identical admission and conflicting reuse.
- `IntentWorkReceiptTests`: durable admit before working acknowledgement; one
  actual consumer invocation; recorded terminal receipt before report; crash
  before/after dispatch; unknown effects not rerun; timeout/no-report completion.
- `FaceIntentReportTests`: working is nonterminal; wrong source/owner/executor/
  epoch and late/duplicate/conflicting report cannot complete pending work.
- `RuntimeAuthorizedFaceWorkTests`: installed guest -> admitted ordinary action
  -> actual authorized registered consumer -> authenticated report -> exactly one
  SDK-admitted terminal provider function result, without a parallel executor.
- `FaceAsyncAcknowledgementTests`: bounded immediate honest cue after admission,
  no early function completion, continued conversation only on supported provider,
  delayed actual completion, barge-in/revocation before result disclosure.
- `FaceUnavailableWorkTests`: unavailable `ask`/`remember`, missing app service,
  denied authority and lost hub all terminate honestly without effect or success.

These are proposed test gates, not tests run by this ADR-only change. Native
macOS/provider timing and acoustic proof remain separate from schema conformance.

## Approval

Pending independent architecture/security review. Submission is a prerequisite,
not acceptance or permission to bypass an executor's existing authority.
