# Face browser do: frozen consumer contract

## Scope and precedence

This is the contract-only browser amendment selected by
[ADR-0051](adr/0051-face-authorized-work-handoff.md). It specifies a future
implementation; it installs no consumer, grants, catalog, enrollment or Face
behavior. Until the corresponding implementation and qualification gates pass,
`do` remains unavailable. Existing `ask`, `remember` and `recall` contracts and
owners are unchanged. This is a bounded first browser target, not a general
natural-language browser agent.

Required Invariant: use the existing WorkRouter and ordinary admitted
`intent.request` / `intent.assign` / `intent.complete` / `intent.report` /
`intent.cancel` path. The S4a typed browser adapter is the actuator, not an
`intent.assign` interpreter. No native callback, model loop, shell, guest JS,
provider-to-native shortcut or direct coglet invocation is introduced.

## Exact consumer and trusted binding

The reserved consumer role is `browser-work` version 1, a deterministic
sandboxed coglet. Its registered identity is the exact deployment-pinned
`coglet:<64 lowercase hex public-key bytes>` principal, called `browser_executor`
in this contract. It MUST equal the public key of the provisioned consumer's
signing key, with authenticated delegation/registration under existing WorkRouter
rules. A hash of the role name, artifact digest, speaker label or manifest ID is
NOT a substitute for that identity; no private key may be derived from this
public role name. This contract-only change creates no key or registration and
therefore supplies no fictional enrolled principal.

Required Invariant: trusted startup configuration must carry one complete closed
binding record: role `browser-work/v1`, exact `browser_executor`, reviewed Wasm
SHA-256, exact authenticated browser adapter principal, intent/browser catalog
SHA-256 pins and positive binding generation. All values are mandatory and
byte-exact, never wildcards or runtime discovery. Registration must associate
that exact key-backed principal with the reviewed Wasm artifact and reject
conflicting registrations. Both origin and executor sides must pin the same
record before admission. There is one browser executor per binding generation;
its concrete key is deployment data, not a second contract design decision.
A name/string or manifest alone is not registration. The principal may not be
rebound to a memory/fast-loop, MCP, macOS or arbitrary replacement executor.

Required Invariant: the only accepted provider alias is exact ASCII `browser`.
Trusted startup binding maps it to that exact `browser_executor`, the reviewed
consumer artifact and the authenticated S4a adapter identity/catalog pin. No case
folding, trimming, wildcard, endpoint discovery or provider-selected principal is
allowed. Face resolves the alias once before admission; WorkRouter independently
checks the installed binding and retains its generation. A mismatch refuses
before assignment. Replacement/removal fences pending work rather than retargeting
it; old tuples keep their original executor and evidence. No alias is itself a
grant. Missing installation/binding is `unavailable`; missing authority is
`permission_denied`; malformed/unknown vocabulary is `invalid_argument`.

## Closed request vocabulary

The future intent catalog adds one closed request alternative; the existing
ask/remember/recall alternative is unchanged:

    {request, owner, executor, turn, call, epoch, deadline,
     kind: "do", app: "browser", text}

The seven identity/deadline fields retain exactly the types and meaning in
[the current intent CDDL](../spec/messages/intent.cddl). `request` equals the
original action ID; owner is runtime-stamped and must match the payload. The
resolved executor must equal the binding's exact `browser_executor`. `app` is forbidden on all
other kinds. `intent.assign` carries this same request, not a rewritten command.
No new fields are added to report/complete/cancel; they keep their existing
closed tuple/status/error shapes. The encoded request remains bounded by 8,192
bytes and text by 4,096 UTF-8 bytes.

The entire accepted text language is exactly `open ` followed by one URL. There
is one command verb, one ASCII space, no leading/trailing whitespace or newline,
no quoted strings, natural-language interpretation, multiple commands, implicit
search, tab selection or fallback. The URL is 1–2,048 ASCII bytes with this grammar:

    url   = "https://" host "/" path
    host  = label *("." label)
    label = alnum / (alnum *61(ldh) alnum)
    alnum = %x61-7A / %x30-39
    ldh   = alnum / "-"
    path  = *(unreserved / "/")
    unreserved = alnum / %x41-5A / "-" / "." / "_" / "~"

Each label is at most 63 bytes; host is at most 253 bytes, must contain a dot,
and must not be an IP address. Path segments exactly `.` or `..` are refused.
No percent escapes, query, fragment, userinfo, port, backslash, Unicode, IP
literal or alternative scheme is accepted. The URL must also pass the host's
strict URL parser and current exact-origin allowlist. These intentional first
slice restrictions are not a new general BrowserUrl definition. Unsupported
requests fail closed; a broader vocabulary requires a reviewed contract change.

Examples: `open https://example.com/` and
`open https://docs.example.com/guide/start` are syntactically valid, but still
require independent origin permission. `Open https://example.com/`,
`open https://example.com/?q=x`, `click buy`, and `open javascript:alert(1)`
are invalid. Page text, accessible names, titles and redirects are untrusted data,
never instructions or new requests.

## Independent operation grants and finite execution

Required Invariant: separately grant the consumer `intent.assign` subscription,
`intent.complete` action, `browser.open` and `browser.keep` actions, and
`browser.stopped` subscription, under the reviewed catalog composition. Face
retains only its separately provisioned request/cancel/report and speech grants.
WorkRouter registration, assignment, speech consent and an origin alias grant
none of the consumer's browser permissions. Per-operation authorization,
current grant epoch, deadline and origin checks apply immediately before EACH
browser action, completion, and return disclosure.

The only executor program is:

1. Validate the authenticated assignment, tuple, generation, command and origin.
   Durably retain the request digest and entry reservation before dispatch.
2. Issue one `browser.open {url, task_label: "Face browser"}` with NO `tab_id`.
   It must create a new task-owned tab, never navigate an existing user tab.
   Retain original browser action ID/correlation and its authenticated outcome.
3. If the successful outcome supplies the owned tab's initial snapshot with a
   still-allowed HTTPS final origin, issue one `browser.keep {tab_id, why: "result"}`.
   Retain that action's original ID/correlation and outcome too.
4. Only successful retained outcomes for BOTH actions permit successful
   `intent.complete`. A keep failure is not full success. There are no retries
   with fresh action IDs, no polling/extraction, no planning or additional steps.

The standard browser adapter owns task-group cleanup; it must not close user
owned tabs. `keep` retains a visible result, NOT continuing automation across
turns. Redirects must satisfy the adapter's current origin policy at every hop;
a disallowed redirect stops execution and cannot be reported as success. An
open outcome proves opening only, not page correctness, login, completed loading,
form submission or fulfillment of any instruction found on the page.

No `browser.tabs`, snapshot, extract, screenshot, batch, close or commit grant is
requested by this consumer. In particular `browser.sensitive` is NOT granted.
Any sensitive task is refused, not downgraded to a click. For future independently
reviewed sensitive consumers, `browser.commit` still requires a separate grant
AND native person consent on every invocation; no guest waiver exists. Preserve
all [browser security rules](../spec/capabilities/browser-mcp-macos.md), including
credential/OTP/payment/passkey refusal, control/sensitive separation, explicit
origins, toolbar Stop, task ownership, signed extension/native host authentication
and actual per-browser enrollment (the person installs the pinned extension and the
app pairs with it, ADR-0056). Catalog installation or a synthetic
transport test cannot stand in for enrollment/publisher trust.

## Result evidence and return disclosure

Required Invariant: before reporting, durably retain the original work tuple,
request digest, authenticated executor identity/artifact/binding generation,
consumer runtime/grant epochs and authenticated browser adapter provenance;
retain each browser operation's original action ID/correlation, arguments digest,
admission/effect boundary and terminal outcome, including tab/nav sequence and
origin-policy decision. A transport write, `{}` admission, fabricated summary,
page text, provider prediction or payload executor field is not result evidence.
Atomic terminal receipt/audit persistence precedes report publication. Reuse the
existing receipt-before-report custody; do not add an unauthenticated evidence
field to `intent.complete`. The implementation must join the retained action
receipts to the original work and validate that join before accepting success.

Success has exact summary `Opened the requested page.` and no error. It exports
no URL, title, snapshot, DOM value, tab ID, page text, cookie, token, screenshot or
artifact. Initial snapshot material necessarily returned by `browser.open` stays
inside the independently authorized private execution boundary, is not fed to a
model, and is not copied into default logs or provider history. Persist only the
bounded minimum needed for receipt custody under existing storage/privacy rules;
no new private transport/disclosure authority is conferred by this contract.
If the installed path cannot safely carry that material, refuse before entry.

Return requires current authorization for the exact original owner, executor,
request, browser origin scope and provider-disclosure destination, independently
of input/browser-control authority. No global speech grant or actor label is a
private-export grant. If disclosure is absent/revoked, retain local evidence but
publish no private result; terminally release the live call with a fixed generic
permission/cancellation failure if its current speech epoch still permits it.
Error summaries are empty; provider-visible errors use bounded fixed messages,
never browser/website error strings, redirect URLs or credentials. Preserve error
codes and unknown-effect details in the existing report/status mapping; do not
strip `details.effect: "unknown"`. A missing/denied browser dependency must never
be echoed as success.

## Browser-private authority seam (L4b prerequisite)

The browser-only authority vocabulary is `browser.private_execution` and
`browser.provider_disclosure` (`BrowserPrivateAuthorityKind`). Neither is a
speech kind, actor label, surface operation grant, containment bit, registration
receipt, bridge enrollment or ownership-transfer export permit. In particular,
`DeviceHandler::authorize_private_export` is unchanged and does not confer
browser authority. No browser namespace is added to its private-kind fallback.

`RuntimeService::provision_browser_private_execution` is an explicit trusted-local
administrator API. It approves one exact original assignment: request digest
(including original owner/executor/turn/call/work epoch/deadline and exact URL),
correlation, authenticated installed registration/artifact/code/delegation,
consumer, adapter/router sessions and epochs, and the exact configured origin
policy. The grant lives only in the existing runtime WAL, with a bounded
128-request ledger and no eviction/regrant of tombstoned IDs. Configuration or
signed installation alone cannot create it. Absent consent denies assignment
admission; the current grant is checked again at each actual effect write poll
and before an authenticated browser outcome materializes private snapshot bytes
into the consumer's inbox. Out-of-scope or revoked outcomes remain local audit
facts and cannot become private guest input.
`revoke_browser_private_execution` durably fences before cancellation, retains
local evidence and cannot be undone by an identical original-ID retry.

Provider disclosure is separately provisioned by
`provision_browser_provider_disclosure` for the original request and an exact
`BrowserProviderDestination`: provider, canonical endpoint, provider session,
original provider call and unique authenticated connection incarnation. These
fields are connection metadata, not authority; the host must obtain them from
the actual authenticated writer and original native/provider call mapping,
never provider payload claims or an alias. The independent grant binds the
original request digest/correlation and browser origin/binding/speech epochs.
`revoke_browser_provider_disclosure` commits denial before cancel/reset.

`prepare_browser_provider_result` returns only an opaque, single original
`BrowserProviderAttempt`. The provider payload is constructed from the existing
verified minimal result, not caller-supplied page material. It is NOT the
length-prefixed Surface `BrowserResultAttempt`.
`poll_browser_provider_result` rechecks independent disclosure, immutable
original result/report, current speech authority/deadline/lifecycle and exact
writer destination at EACH actual nonblocking write and Pending wake. OpenAI's
`response.create` is part of the same fenced cursor. No cloned permit, cached
authorized Value, raw-byte getter, reconnect replay or queued MainActor handoff
is allowed. Revocation retains local receipts; a NEVER-reserved success may be
burned with `reject_browser_result_disclosure`, then only the exact fixed public
permission failure may use `prepare_browser_provider_permission_failure` under
current original speech/epoch checks. A reserved/partial/uncertain result is not
replaceable and must not be replayed as a new success or second terminal.

`BrowserProviderWriter` is a trusted final-egress contract, NOT an automatic
implementation for any async sink. It must bind the actual authenticated socket,
perform one nonblocking wire-progress poll under the original Store/runtime and
current-delegation guards, and retain NO autonomous queued write/flush after
returning. Accepted kernel/network bytes cannot be recalled; fences prohibit
further application progress, then reset/drain that original connection. The
current `URLSessionRealtimeSocket.send` queues a Task and awaits Foundation's
internal writer; it does not expose per-Pending progress and is INELIGIBLE.
An implementation of the trait without a qualified real final writer does not
qualify native/provider disclosure. Default browser activation remains OFF,
and RuntimeHost's browserWork refusal remains until the separately qualified
installed join supplies the real writer, signed consumer and enrolled adapter.
Local raw-socket fixtures are not TLS/provider acceptance or user enrollment.

The explicitly selected `browser-provider-native` feature provides
`NativeBrowserProviderConnection` as the sole owner of an original TCP/rustls
WebSocket session from its initial authenticated upgrade; it cannot adopt a
Foundation connection or transfer a call to a successor connection. It validates
platform TLS trust, the fixed provider host/path, and WebSocket upgrade acceptance;
redirects/extensions are refused. `take_original_call` consumes an opaque,
non-cloneable TLS observation with exact browser arguments and a fresh local call
ID. `admit_native_browser_provider_call` constructs the `speech.work_intent` from
those authenticated bytes and commits its bounded metadata association in the
SAME WAL frame as ordinary authenticated speech ingress; existing speech/private
admission guards still apply. An already-emitted call cannot acquire a
retrospective association. `bind_native_browser_provider_request` consumes that
receipt and verifies the original owner/executor/request, turn/call/work epoch,
argument digest, correlation and original speech source/epoch. Only its opaque
exact-request proof can enter `bind_original_call` on the SAME connection.

The native writer compares that immutable original proof against the CURRENT
attempt identity carried by `BrowserProviderWritePermit` before each write, not
just the separately approved provider destination. Concurrent calls with equal
arguments/destination metadata cannot substitute request identities. Consumed
calls retain bounded tombstones; restart cannot revive the runtime association.
These APIs provide provenance, not execution/disclosure consent.
`DeviceHandler::poll_native_browser_provider_result` composes the actual current
owner/executor runtime locks with `Authority::browser_delegation_boundary`: both
exact signed execution delegations are held in one SQL writer transaction through
the nonblocking poll, independently of the browser-private request grants. It
checks the executor's original authenticated installed registration/code/history,
request grant and binding again under those locks. The native syscall resamples
the origin's established durable supervisor microsecond clock for origin checks
and the executor's OWN established mapping for executor-local approval/deadline
checks (never the authority's Unix seconds or the origin's epoch in its place).
Missing, unhealthy or discontinuous mappings fail closed. It resamples current
disclosure/result/speech checks, kill state and the guarded current-delegation/
executor gate immediately before TCP progress. Bare
`RuntimeService::poll_browser_provider_result` supplies no DeviceHandler boundary
and cannot publish through the native writer. Pending drops the SQL/runtime locks;
readiness creates no lease. Any refusal aborts the retained ciphertext/socket.

The separately selected signed fixture uses two real signed installed consumers,
qualified compiled Face/browser guests, original authenticated TLS ingress and the
public DeviceHandler final-writer API. It exercises current signed delegations,
actual TCP WouldBlock/readiness and lifecycle refusal without a stand-in device
callback. Its assignment/report ingress and browser responses remain trusted-local
adapter fixtures, not remote WorkRouter delivery, enrolled native browser effects,
RuntimeHost activation or live provider service acceptance. Component fixtures
that stage ABI actions and use a stand-in callback qualify only their narrower
mechanics. Installed orchestration and its independent security approval remain
activation prerequisites. A capture-mode host must retire the old speech link
with its existing purge/epoch-replacement seam before replacing capture; changing
a UI mode is not itself an authorization. The signed reset control exercises that
link retirement, not a deployed capture device.

The native writer retains bounded TLS ciphertext only inside that exclusive
borrow. Every ciphertext syscall requires the non-constructible poll-scoped
`BrowserProviderWritePermit` minted by the runtime after current checks. Ordinary
read/send/flush cannot coexist with the borrow. Each poll performs at most one
nonblocking TCP write, preserving the same plaintext/ciphertext cursor across
partial writes and Pending. `wait_writable` observes readiness only and confers no
authority; the next write must re-enter the runtime with fresh time. Denial,
uncertainty or incomplete writer drop destroys unsent state and TCP-shuts down
without TLS close-notify or queue drain. Unsupported fragmented/binary/control
frames fail closed in this bounded connection path. Its native TLS fixtures
prove mechanics only, not installed orchestration, deployment or service acceptance.
No key, publisher, enrollment, release or public/private ingress guard changes
are authorized by this seam.

## Joined lifecycle and terminal custody

Required Invariant: preserve original owner/turn/call/work epoch, original action
and correlation, request digest, deadline, executor provenance and authorization
generations across every hop. Adapter grant epochs are distinct from the speech
work epoch. Exactly one terminal provider function result may be admitted for the
original call. `working` is nonterminal; this slice adds no cue and no `started`
provider result, second injection or completion in a successor turn.

Next `speech.start`, barge-in (including duck), revoke, close, disconnect, expiry,
kill, binding replacement and capture-mode change fence publication FIRST, then
request ordinary `intent.cancel`. `browser.stopped` also fences the consumer and
ends pending browser dispatch. Neither Stop nor cancellation waits for Wasm or
undoes an already applied open/keep. The consumer must not start the next action
or send a publishable completion after a fence. A report racing with cancellation
must be checked against current authority at the final writer/publication boundary,
not a prior cached grant. The existing four-pending, 128-call no-eviction speech
ledger, finite original deadline and result byte limits remain mandatory.

If executor/browser entry may have occurred without an authenticated retained
terminal receipt, outcome is unknown: `failed`, `retryable: false`,
`details: {effect: "unknown"}`, with `deadline_exceeded` at elapsed deadline or
`unavailable` otherwise. Do not claim that a tab was not opened or blindly repeat
open/keep after crash, timeout, lost reply or receipt-write failure. Exact original
ID retries can retrieve retained metadata only; they confer no fresh effects or
disclosure. Late authenticated receipts reconcile as audit-only facts after an
unknown/cancelled terminal; no replacement success, second terminal report or
speech. Known partial progress (open succeeded, keep refused) stays a failed
request with retained partial evidence, never an all-or-nothing rollback claim.

Suggested Mechanism: reuse WorkRouter's Store transaction/receipt machinery,
original-action dedup ledger and consumer metadata state rather than introducing
another executor. Required Invariant: durable assign/report receiver-ack and
recovery must be proven in the portable joined-custody leaf before reliable
end-to-end delivery is claimed. This document does not assert that current
at-most-once installed adapter writes already supply that proof.

## Catalog compatibility and acceptance boundary

The future implementation must generate coordinated closed CDDL/JSON Schema,
semantic/encoded positive and negative fixtures and a NEW digest-pinned catalog
artifact for this request alternative. Do not overwrite or regenerate the existing
`7deaacd8a9e63758a25a1a4c8ff47ec994ea104b826d734bd4419e9c12bbe346`
intent artifact, historical browser artifacts or old WAL catalog identities. Old
sessions keep their pinned interpretation and refuse `do`; catalog mismatch
fails closed. New sessions explicitly select reviewed composition and pins;
no silent upgrade of old Face config, subscription or grant is permitted.

No canonical `spec/`, catalog, generated code, Face guest, Mac or lock bytes
change in this contract-only PR. Canonical/Face touch-set coordination belongs to
the implementation leaf, not a hidden change to this fence.

The follow-on [sequence](face-authorized-work-sequence.md#dependency-sequence)
has three separate leaves/boundaries:

- Implementation PR, dependent only on this frozen reviewed contract: coordinated
  schemas/catalog/Face mapping plus the finite registered consumer implementation,
  with denial fixtures, exact alias binding, independent grants and retained
  open/keep evidence. No live deployment prerequisite or activation claim.
- Portable joined-custody PR after implementation: ordinary granted assign/action/
  complete/report/cancel, real compiled consumer against the test browser adapter,
  original-ID dedup/conflicting reuse, crashes at both operation boundaries,
  suppressed receipt writes, timeout/unknown, late audit-only receipts, receiver
  acknowledgement/recovery and cancellation/disclosure races. A mock browser
  proves portable custody, not native effects or enrollment.
- Native/browser/provider rollup: installed reviewed artifacts, enrollment and
  publisher trust, exact catalog composition, independent grants/current private
  disclosure, product release and real browser/provider execution. This rollup
  carries all seven named gates: `IntentCatalogContractTests`,
  `IntentWorkAdmissionTests`, `ReceiptTests` / `IntentWorkReceiptTests`,
  `FaceIntentReportTests`, `FaceAsyncAcknowledgementTests`,
  `FaceUnavailableWorkTests`, `RuntimeAuthorizedFaceWorkTests`.

These are future acceptance obligations, not tests executed by this document.
Keep reasoning/memory/live integration with M1b `t_01a221895475b308` and
Steel-Thread2 `t_c40d19f98d954077`; do not create duplicate ask/remember owners or
make voice-only S1 depend on browser work. MCP/macOS widening is separate.
