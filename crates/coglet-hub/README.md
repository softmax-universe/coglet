# coglet-hub — kernel part 1 (in progress)

## Retained-key registration (stopped router)

`coglet-hub register-coglet STATE_DIR REGISTRATION.json` signs and durably
registers one coglet with the existing `Kernel::register` API. Invoke it once per
compiled Face/browser guest, using their distinct retained coglet keys and the
same actual retained device identity. This command holds the normal state lock;
stop the router before running it. It never generates a principal or replaces an
existing registration. `STATE_DIR/hub.key` must already contain the hub's 64 hex
characters. Device identity files use `coglet identity`'s **32 raw bytes**;
coglet keys accept the existing raw or hex representation.

The bounded, closed JSON object requires every field (paths should be absolute):

```json
{
  "hub": "<retained hub public key>",
  "device": "<retained device public key>",
  "coglet": "coglet:<retained coglet public key>",
  "device_key_path": "/private/device.key",
  "coglet_key_path": "/private/face.key",
  "grant_generation": 1,
  "delegation_generation": 1,
  "expires": 1800000000,
  "methods": ["manage.patch", "hub.install", "hub.start", "hub.status"],
  "events": [],
  "actions": []
}
```

Use an explicit future Unix expiry and the independently reviewed exact method,
event and action policy; the example is not a browser/speech policy. All three
public pins must match the retained keys. State/config/key files must be private,
current-UID-owned regular files; key/config symlinks are refused. Identical retries
produce the same signed proof and preserve Kernel's immutable policy checks.
Stdout contains `registration` and `peer` (a proposed enrollment grant fragment),
not secret keys. Before the device's FIRST enrollment, combine each fragment's
`peer.grants` with all existing reviewed grants for that device in exactly ONE
startup `peers` entry. Preserve each exact `method`, `target`, `expires` and
`generation`; reject conflicting entries for the same method/target rather than
broadening them. For two guests on one device, the entry contains both guests'
exact-target grants, plus any existing device grants. Never append a second
same-device peer entry: startup refuses duplicates rather than silently issuing
an invitation that loses the earlier grants. The CLI does not merge or rewrite
startup configuration for you.

An already-enrolled device CANNOT expand its grant set through another invitation
or this command. Registration may still be retained, but the new coglet remains
unusable unless the device already has the exact required grants. Otherwise stop
and use a separately authorized enrollment/authority lifecycle; do not delete
`kernel.db`, rotate retained keys or assume restarting installs new grants.
Use `registration.delegation` as the protected signed build recipe's
`delegation.signed`, with an explicit operator-chosen delegation ID, then use the
existing `coglet deploy` managed build/sign/transfer/install/start saga.

Registration is **not enrollment**: stdout explicitly reports
`enrollment_grants_installed:false` and `runtime_authority_installed:false`.
The existing enrollment, protected operator policy, device-side exact scopes,
local capability grants and target pins must still be provisioned independently.
It grants neither browser execution/disclosure consent nor browser-process,
adapter, WorkRouter or provider authority. Named CLI checks:
`cargo test --test integration --locked -p coglet-hub  `. -- registration_cli:: registration_cli_negative::

## Finite installed browser process (default OFF)

`cargo build --locked -p coglet-hub --features browser-installed-host --bin browser-installed-host`
builds the child-owned WAMR composition above the runtime/hub dependency boundary.
`browser-installed-host --config /absolute/protected.json` consumes one bounded
newline-terminated original-provider bootstrap record from stdin with exactly
`provider`, `token`, `model`, and `session`. Tokens never enter argv/environment,
logs, or persistent config. `--features` is a credential-free capability probe.

The closed config names the existing protected hub root, its SAME `kernel.db`
Authority, validator, exact installed device/pins/adapters, origin/executor
witness scopes/generations, binding, household and `lifetime_ms` (1–30000).
It revalidates real signed managed recovery; it does not install/start targets,
forge a hub request, create an epoch, reset source history, or adopt prior calls.
An incompatible epoch or previously used original speech source fails closed.

The trusted app must create three distinct anonymous socketpairs at spawn: fd5 for
recipient-acknowledged original control, fd6 for the typed Surface bridge and fd7
for the trusted native administrator (never provider/guest/native-messaging input).
fd6 MUST come from the already authenticated, opted-in native browser owner via
`InstalledBrowserSurfaceStream`; UID and a config binding are not enrollment.
After the original provider upgrade, stdout emits a `stage: clock` metadata
record from the actual retained runtime sample, allowing that SDK bridge to
start in the same epoch. `stage: ready` follows installed supervisor/control
handoff. The app must not emit its first speech event before this handoff.

The original control channel accepts closed setup/audio/begin/commit/cancel/
truncate commands and chunked reads from that SAME original TLS receiver.
Setup advertises only browser `face.do`; arbitrary provider JSON, text injection
and tool-result sends are not media operations. Final results still require the
existing Store/current-runtime final writer and its completion receipt.
Execution and disclosure remain separate explicit administrator decisions;
neither startup nor media setup grants them. fd7 accepts one bounded newline JSON
request at a time: `{"op":"pending"}`, or `{"op":"execution","request":"<32 lowercase hex>","allow":true}`,
or the independent `disclosure` operation with the same request/boolean fields.
The process reconstructs the ordinary original request from its Store, never an
IPC-supplied assignment or destination. Decisions are immutable in this original
lifetime. An `ok:true` response acknowledges actual supervisor application, not
effect/publication completion. Missing/uncertain acknowledgement requires reap,
not retry/reconnect. Input is limited to 1024 bytes and partial input/reply to one
second. No response contains page/provider payloads. The process fences before joining
control, never reconnects, and has a 31-second OS-exit backstop for blocking
startup work in addition to the installed deadline. The app must still reap the
original child before SDK/actuator teardown. RuntimeHost now has an explicit
`startInstalledBrowser` acquisition path: protected exact-pair selection,
anonymous stdin/fd5/fd6/fd7 spawn, actual paired-clock mailbox handoff, finite typed
bridge negotiation, original speech SDK/FIFO and native ingress owner. It admits
both installed manifests only after the child and SDKs have actually started.
Generation-bound closed media and independent administrator APIs expose no raw
provider/final-result writer. Stop/expiry/SDK failures synchronously reap before
native teardown; no source or ledger reset is available. Ordinary `start()` still
refuses browser work. The app's authenticated BrowserBridgeService selection,
voice/media creation and cold-event ordering, administrator UI, managed signed
install/start and signed packaging remain unfinished. This draft integration is
not browser-do activation or deployed qualification.

## Explicit installed browser supervisor (default OFF)

On Unix with `browser-provider-native`, the embedding host can explicitly call
`browser_supervisor::BrowserInstalledSupervisor::open`. It consumes the existing
Store, the hub's retained `operator::socket::StateLock`, actual DeviceHandler,
independent origin/executor witnesses, signed binding, original authenticated
browser channel, original native TLS connection and original speech session.
It neither installs nor starts guests, enrolls an adapter, creates grants, selects
a replacement clock, supplies private execution/disclosure consent, or changes
RuntimeHost's default browser refusal. Startup is bounded to at most 30 seconds;
the supplied native peers must continue their normal health/control service.

Required Invariant: commit startup custody before exposing a native control
handoff. Keep the same sole installed router and original Rust/Swift peer, fence
publication synchronously before ordinary teardown, and never replay an uncertain
effect or terminal in a successor process. `retire(StopReason)` closes the original
provider/speech and router channels before its durable write; storage failure
leaves publication closed and is retryable for durability only. Drop performs the
same fence; a failed Drop write remains recoverable from the active marker.

Suggested Mechanism: retain this owner in the existing serialized embedding host,
call `poll` on bounded blocking execution, give `handoff` once to the original
Swift native-control adapter. `poll` also discovers the original admitted calls'
committed Face requests and drives at most one actual compiled terminal through
this router's Store boundary. It retains the same opaque publication across
Pending, with a fixed 100 ms local progress budget; exhaustion destroys unsent
ciphertext and retires the lifetime, never retries the original publication.
Only the completed final-writer receipt can enter the SDK terminal queue.
Undecided disclosure remains pending before reservation. An administrator may
grant disclosure separately or explicitly call `refuse_denied_terminal`; only
the compiled fixed public refusal may then use the no-private-disclosure path.
`drive_original` remains the serialized ingress/administrator seam: never await
inside its callback or drop/recreate a Pending cursor. This library is not wired into default
`coglet-hub serve` or RuntimeHost startup and is not browser-work activation.

Lifetime metadata is in the SAME Store file. Existing StateLock excludes another
process; a retained same-process lease rejects overlapping supervisor instances.
Recovery first fences retained local-pair WorkRouter items, writes nonretryable
`unavailable`/`details.effect=unknown` terminals for unresolved originals, and
preserves known terminal bytes as audit history with publication cancelled. It
uses no recovered wall-clock-to-runtime mapping, delivers no receiver event and
never renews consent, reconstructs a native call or generates provider output.
Foreign households/pairs stay unchanged. The selected lifetime identity cannot
silently change to hide old custody. A new incarnation needs fresh original
channels and all existing admission checks; recovery does not itself start one.

Named Store/process checks are `browser_supervisor::tests::supervisor_*` in
`cargo test --locked -p coglet-hub --features browser-provider-native --lib`.
`supervisor_sigkill_starting_and_running_recover_unknown_without_replay` kills an
actual child at both committed lifetime states (Store fixture, not browser effect
qualification). Explicit signed native selector
`installed_supervisor_original_peer_startup_and_fence` in the runtime's
`browser_installed_owner` target uses the real signed DeviceHandler/compiled guests
and TLS peer with an embedded browser fixture; it is not native enrollment or L4.
`installed_supervisor_compiled_terminal_uses_finite_original_driver` and
`installed_supervisor_explicit_disclosure_denial_uses_compiled_failure` exercise
late disclosure decisions, actual compiled open/keep/report, original TLS final
publication and once-only native terminal metadata through that same supervisor.
These also use fixture browser/TLS peers, not deployed provider/browser consent.

## Client-originated intervention sender

On Unix, the trusted embedding/operator owner configures the production
`operator::service::Service` with
`async fn configure_sender(&self, policy: SenderPolicy) -> Result<()>`, then calls
`async fn send_client(&self, peer: PeerIdentity, request: serde_json::Value) -> Result<serde_json::Value>`.
`PeerIdentity` must be obtained from authenticated OS credentials by that owner;
this in-process API is not an authentication protocol and must never accept a
UID from client JSON. `coglet_mock::hub::MockHub::service()` exposes the identical
Service API on the mock listener, not a raw `Session::request` bypass.

`SenderPolicy { uid, mappings }` is protected operator configuration. Each
`SenderMapping` names one exact actor, optional ticket, device, target, independent
canonical methods, exact write paths, validated inbox relay sources and Unix
expiry. The closed method set is `manage.write`, `manage.pause`, `manage.step`,
`hub.inbox`, `hub.receipt`, `hub.cancel`. The caller supplies an unchanged current
`hub-request`: write/inbox provenance is in params; all other provenance is at
request level. Missing actor is invalid; a foreign actor/ticket/UID, ended ticket,
missing method grant, disallowed write path or unvalidated inbox source refuses
before device I/O. No alias, ticket omission fallback or kernel-actor substitution
is supported. Existing lifecycle, patch, action and observation senders retain
ownership of their separate paths; this is not a generic arbitrary-method relay.

Kernel checks intersect the protected policy, current registration/device,
enrollment, exact peer method grant, signed delegation and shared Authority's
exact actor/ticket scope before admission and every transport poll. Two reserved
sender control slots keep explicit receipt/cancel requests available while all
eight ordinary dispatch slots are occupied; local teardown retains its separate
reserved executor. Successful replies must identify the exact requested original
operation, including nested step receipts. Receipt and
cancel also require the retained original UID/target/actor/ticket and current
original-method authority; a foreign scope cannot probe an operation ID. Policy
replacement retires old Service policies through a digest in the sole Store.

Mutation intent (excluding timeout), original envelope and attempted marking are
retained with audit in the existing Kernel Store before I/O, capped at 4096
permanent IDs. A repeated/ambiguous mutation is never resent: an identical retry
queries `hub.receipt` for the original operation and returns that wire reply
(which is a mutation receipt even when the original was `manage.step`). Recovery
therefore needs an independent receipt grant. A transport error remains uncertain,
not an applied or cancelled claim. `hub.cancel` returns the receiver's result,
including conflict; repeating cancellation observes the referenced original.
Receipt-only lookups do not consume permanent mutation capacity. No remote
process execution, runtime effect guarantee, or ticket-ended physical rollback
is implied by this sender boundary.

This is an additive trusted-local library API, not a change to ADR-0047's frozen
read-only `local-2` socket catalog or the `local-1` administration catalog; neither
socket accepts these new operations. Reference and mock encrypted-listener tests
in `coglet-mock/tests/client_sender.rs` exercise production sender policy against
a scripted device observer, not DeviceHandler/runtime effect qualification.

## Completed-memory receiver fence (draft, not private-service qualification)

`work_router::completed_memory_inbox` pairs a channel with sole-Store completed
Work/memory custody and an immutable original receiver delivery binding. Each
actual transport poll checks the exact completed attempt, current dependency
union, exact execution/receiver audience, adapter epoch, shared Authority and
peering state under the same IMMEDIATE writer. Pending releases that writer;
clock observations and first-delivery metadata audit commit in the same Store.
Executed append requires current Write authority; Reconciled permits only
lookup of already-retained delivery custody, never a first append or new ID.
Pure final expiry comparisons follow expensive chain/signature/SQL validation.
An installed fence cannot be replaced through `SessionInbox::with_fence`.

The constructor returns opaque `CompletedMemoryInbox`, never a raw `SessionInbox`
or decoded line. Its `retain_inbox_line()` keeps the actual receiver-allocated
canonical JSONL private and retains it as a bounded immutable BLOB with metadata
audit in the same IMMEDIATE Store transaction that rechecks the complete current
authority. No private-byte handoff occurs after that writer is released; the async
return is `()` without a presence bit. Absence is an authorized no-op (not a
negative receipt); absence after retained positive evidence refuses. A future
consumer needs its own current-authority transaction, not a getter/export lease.
The four shared worker slots remain owned with decoded bytes until blocking
retention retires, even if its async waiter times out or is dropped. Already
started local retention is not cancelled by abandoning that waiter; same-ID
recovery remains authorized, exact and idempotent. Rows are at most 65,536 bytes,
with at most the existing 4,096 immutable delivery bindings; no separate database
or registry is introduced.

This API remains unqualified for private serving. Store and scripted encrypted
Session controls are not real DeviceHandler/compiled-memory execution, provider
fencing, full native qualification or hosted acceptance. Production private
Work/peering/provider guards remain closed. No provider, live brain, native guest,
hosted deployment or cross-host application proof is implied.

## Current enrolled-session lifetime fence (not private-provider qualification)

`operator::service::Service::pin_gateway_session` pins the actual currently
attached, live, enrolled Hub-role connection. Its opaque `CurrentSession` cannot
be reconstructed from a saved token or channel binding. It holds only a weak
reference to the owning Service. Replacement and detach retire the exact local
lifetime permanently; reattaching the same connection/token cannot revive an old
pin. Dropping the owning Service also refuses old pins even if a registry Arc
survives in another worker.

`CurrentSession::try_with_current` holds the existing session registry through
one synchronous bounded callback and checks exact current token, local/peer,
role, TLS channel binding, lifetime and caller cancellation/deadline before and
after it. Replacement/detach therefore cannot interleave with that callback.
Contention/poison refuses immediately; there is no lock wait while a Store writer
is held. Only the gateway's read-only journal acquisition, on its own blocking
worker with no other lock held, waits out contention until its deadline.
Equal-token reattachment conservatively retires old pins; lower-token
attachment and stale-token detach leave the selected successor intact. The
lifetime map has one entry per selected connection, bounded by the existing
128-peer registry; it is not persistent authority or a second database.

The trusted provider owner must acquire its sole-Store IMMEDIATE writer and
validate full current Query/ProviderDisclosure dependency union, Work, adapter,
configuration and actual committed request provenance first, then enter this
fence and sample fresh trusted time immediately before the actual socket syscall
or receipt COMMIT. Never acquire Kernel State from inside the callback, await,
query readiness, resolve secrets, perform blocking I/O or call attach/detach.
The lock order is Store writer -> session registry -> local lifetime map. No
registry mutation acquires a Store writer. A callback effect followed by a
refusal remains uncertain; TCP bytes already written cannot be revoked.

This API is not runtime readiness/process authority, an outbox owner, a provider
gate, receipt settlement or private-service enablement. Existing gateway wiring
and private guards are unchanged. Five named `current_session_*` unit tests use
real authenticated QUIC enrollment/reconnect, including production
`Service::connection`, registry serialization against an actual SQLite effect,
retirement/reattach, retained-registry Service loss, live connection closure,
wrong-role, contention, cancellation and post-effect uncertainty controls.
They do not execute a compiled memory or fast-loop guest or a real provider.

## Authenticated gateway journal acquisition

The configured ordinary gateway now acquires records through a fixed-source
journal owner. It pins the actually selected enrolled Session under the existing
Service lifetime lock, rejects a snapshot/pin race, and serializes every async
request poll with connection replacement/detach. Pending releases that lock;
retirement prevents the next poll, while the existing three-second page timer
bounds a transport that never wakes. This is not an instantaneous revocation or
proof of remote application processing. The shared Session reset guard remains
the transport's cancellation mechanism.

Only the authenticated bounded page reader constructs its opaque acquired step.
It validates the complete fixed code/manifest/target/trace/profile/hash chain;
self-hashed JSON from an arbitrary caller is not an acquisition constructor.
Absence, decoded completion and cursor acceptance also check the original live
source. A consumer binds the original request durably before accepting the step;
refusal leaves the cursor unchanged, and restart reacquires from step zero with
original-ID dedup. An acquired step cannot advance another origin or connection.
The existing 16 MiB aggregate, 64 KiB page, 60-second transfer and three-second
page limits, readiness checks and public wire contracts remain unchanged.

This is authenticated ordinary-record acquisition, not a sole-Store private
provider owner. The configured gateway still uses its existing separate ledger.
Full-union Query/ProviderDisclosure, current readiness/process lifetime,
Work/memory/receiver/configuration custody, one-shot monetary claim, actual
socket/receipt writer fencing and compiled private composition remain separate
requirements. Private Work/provider/manage-read guards remain closed. Four
`authenticated_journal_*` tests use actual encrypted enrollment and multipage
requests, MockEngine ABI LLM records, SQLite binding/reopen, malformed/self-hashed
controls and a genuinely paused transport. They do not run a compiled product
guest, DeviceHandler or provider, and do not qualify live deployment.

## ADR-0048 production metadata slice (not private execution qualification)

[memory-boundary.md](memory-boundary.md) describes the normal-build sole-Store
source/grant/dependency/intent/record/publication APIs, bounded private replay
capsule custody (ADR-0048 Amendment B), atomic actor-session metadata admission
(head/command/write batch/runtime reservation), and authenticated existing
AF_UNIX operator configuration. Capsule reads still require the original live
intent; no historical runner recovery or private service is enabled. Exact per-source startup ceilings and operation
opt-ins are mandatory. No runtime dependency, private data, new frozen hub method,
owner transfer or private export route is enabled. The separate compiled-guest
fixture remains test-only; full M1b.2 execution/export/custody gates remain open.

Hand-edited kernel built from frozen `spec-v0` and current `coglet-proto` APIs.
No product, mindister or legacy/v0 implementation was copied.

## Local WorkRouter assignment admission (not private execution)

Consumer assignment checks the exact item/link, current shared Authority,
peering disclosure and installed adapter epoch in one sole-Store IMMEDIATE
transaction with assignment/audit. The installed service samples trusted host
Unix/router/adapter clocks after writer acquisition and again after authorization;
missing, regressing or expired samples refuse without committing assignment.
Fixed-clock library wrappers remain for callers that supply trusted observations.
`tests/support/work_assign_atomic.rs` exercises independent-writer serialization,
original-ID retry after revoke, final deadline/grant/adapter expiry, clock loss or
rollback, and suppressed UPDATE/audit rollback with authorized positive controls.

This transaction ends before event transport. Returned assignment bytes are not
an execution claim or disclosure lease, and do not acknowledge compiled guest
execution. Private adapter assignment remains refused; authenticated durable
memory Session admission/recovery and provider/result send fences remain separate
unqualified boundaries. No frozen wire method or private export is added.

## Implemented and exercised

- Persistent hub iroh identity; `coglet-hub identity STATE_DIR` prints its public
  node ID. `coglet-hub serve STATE_DIR CONFIG.json` serves `coglet/hub/0`.
- `Kernel` delegates one-use invite/enrollment, exact grants and signed hosting
  delegation to one shared `coglet-proto::Authority`. Synchronous SQLite work
  is dispatched through a bounded blocking budget, not the async reactor.
- Local operator registry with exact surface source/event and actor/ticket/action
  policy. No provisioning RPCs are added to the frozen protocol.
- Durable relay cursor/batch receipts and source watermarks. Nonempty duplicate
  batches are checked before watermarks. Queue acknowledgements preserve permanent
  batch receipts; pending payload delivery tokens do not get reused.
- SQLite WAL/FULL append-only audit, transactional with relay/action retention.
  Invites and event payloads do not enter audit records.
- Full once-mapped action requests retained before reverse-stream dispatch;
  repeated IDs cannot acquire a new deadline or different intent. The trusted
  local adapter must explicitly establish the receiving runtime's epoch offset;
  there is deliberately no guessed mapping or new clock-sync wire method.
- Real two-device iroh test: separate invitations/enrollment, one admitted event,
  local test-coglet decision, reverse action delivery to the other mock surface,
  no duplicate dispatch, matching action-outcome relay and audit observations.
- Local `Kernel::status` is an explicit operator-only metadata snapshot, not a
  remotely authorized debug endpoint. It contains no event contents or prompts.

## Event-kernel fixture readiness

`conformance.toml` waits for `COGLET_CONFORMANCE_READY` on stderr after the
actual local encrypted peer has completed registration and enrollment. Startup
remains under the harness's existing connection and whole-case watchdogs; frozen
case bytes and first/subsequent response deadlines are unchanged. No case
request is executed before readiness.

After `cargo build --locked -j2 -p coglet-hub --example conformance_peer`, run
`python3 crates/coglet-hub/check_conformance_startup.py --output target/hub-startup`
on Linux with a C compiler. The test-only preload delays exactly the first real
SQLite sync process-wide. The same binary and unchanged event-batch-dedup case
must fail its first reply under old exec-only startup, pass with readiness, and
still fail on a delayed actual post-ready reply or a suppressed readiness marker.
This controlled reproduction identifies initialization charged to the reply
budget; it does not identify a historical host's particular disk/scheduler stall.
The helper is never linked into the peer or any production executable. Run the
unchanged ten-case gate separately with `python3 crates/coglet-hub/run_conformance.py`.

The required `conformance` job runs these startup controls and the separate
real-iroh kernel registry once, without quarantine/retries. The default registry
alone does not cover this kernel subset. Report admission requires every exact
implementation/case identity once and zero failures/errors/skips. Failure reports
retain setup/startup/timeline phase, elapsed times, readiness observation and
child state sampled before cleanup, plus bounded stderr. The fixture emits
monotonic startup phase markers only on stderr; stdout remains framed wire data.
These observations localize future failures but do not retrospectively explain
an earlier timeout. In particular, the retained PR427 pre-readiness timeout at
5.023347 seconds remains an undetermined failed run, not repaired or erased by
new instrumentation or later passing qualification.

## M3 components (not freeze or activation qualification)

`Kernel::adopt_initial_promotion(uid, deploy_id, AppliedClient)` is a trusted-local
administrative bridge from this Store's completed initial-deploy saga. UID and ID
select retained records; they are not caller authentication, and this API is not
exposed on a socket, to a factory/guest, or as a hub method. The operator pins the
producer client separately. A fresh authenticated initial-install attestation must
match the exact retained signed build, reconstructed code tree and executable,
original code/install scopes and intent hashes, original receipts, completed saga
and current registered device/delegation. Later code-boundary evidence is refused.

One IMMEDIATE Store transaction retains immutable bounded applied evidence, its
adoption identity, the audit, and an initial `baseline` generation/tree. Only an
absent or pristine empty promotion state with no prior proposal/signing work can
be adopted. Existing burned signing watermarks are unchanged; subsequent
reservation takes their maximum with the imported generation. Identical adoption
retries recheck current eligibility but never rewind later promotion work or add
another audit. Conflicts, suppressed writes and audit failure publish no baseline.

`baseline` is installed code without qualified probation, not `stable` or an LKG.
Proposals from it require its exact nonnull base and generation. Policy replacement
invalidates unattempted proposals but restores `stable` only for matching retained
LKG generation/tree; other live code stays `baseline`. Adoption creates no LKG,
probation, output lease, new startup flag or signer capability. The explicit native
operator saga exercises adoption, independent-connection retry and fault controls;
the ordinary admission suite separately tests baseline/policy behavior. Its gate
and candidate services remain fixture authorities. This does NOT qualify installed
build/dispatch, current staged-tip authority, automatic rollback, or the six M3
end-to-end gates. Retained applied evidence is never treated as a staged-tip lease.
Policy remains DRAFT and no policy-v0 tag is authorized.

`Kernel::promotion_request_installed` accepts only the runtime's opaque in-process
`InstalledPatchBasis`, not caller JSON or preinstall staging. Under the sole Store
writer it matches the current router/device/grant/delegation and exact reader
actor/ticket, proposed state/tree/applied generation, original proposal base, and
either this Store's adopted initial applied identity or complete stable activation
custody. The stable branch requires the current LKG generation/operation, immutable
stable health and applied pins, original stable proposal, unpoisoned check guard,
full reconstructed code, original signed patch, dispatch attempt and applied
receipt. It compares the complete original applied lineage; a matching tree or
applied receipt alone is insufficient. Historical actor/ticket stays original and
is never remapped to the current reader. Old dispatch eligibility is not renewed.
The reservation burns strictly above live generation,
router burned watermark AND receiver floor; bounded immutable basis retention and
its audit commit in that same transaction. Admission rechecks the basis after the
reservation cut. A lost reply replays the original receipt without reallocation.

`Store::installed_promotion_snapshot` recovers that historical bounded input, not
a lease. `Candidate::sign_reserved_installed_and_retain` matches the original
operation, generation, target/device/base/router/delegation and requires dispatch's
existing one-shot signing claim before using the retained basis. Preparation stays
outside the Store writer; runtime CAS, fresh authority, exact signed-byte retention
and original-scope receipt reconciliation remain mandatory. Installed R3 publication
requires the [trusted-local Optimizer operator](optimizer-operator.md), exact native
reexecution and the existing one-shot reserved signing claim. Neither this API
nor an exact-output integer fixture qualifies it.
No policy-local method, 64 KiB frame, frozen hub schema or startup flag is changed.
The in-process operator-saga bridge uses fixture gate/build authorization, with
seeded router burns explicitly labelled allocator controls; an unwitnessed receiver
watermark is rejected, not forged into usable evidence. Production
operator authority and exact installed-R3 native replay are provided by the
separate trusted-local embedding above; durable automatic LKG restore/containment
and all six native M3 acceptance gates remain separate requirements. The real
in-process installed-patch proof confirms that activation revokes its daemon's
output gate and a same-instance enable refuses. The explicit native
`managed_restart::managed_restart_native` test uses the shipped trusted-local
`ManagedDaemon` owner for revoke/drain, kill/reap, single replacement launch and
original-stop/fresh-start/new-gate recovery. It checks unchanged custody/provenance,
revoked/stale/reused-stop refusal, changed generation-13 Wasm executing in stock
`cogletd`, real-clock stable/LKG retention, then original-scope generation-14
successor dispatch and changed Wasm executing in the reopened trusted embedding.
This is dedicated single-target Optimizer host-library orchestration, not a router
control loop, general OS service manager or remote opaque-basis transport. Gate/build
authorization remains fixture-only; physical outputs, production build authority
and all-six-gate M3 acceptance remain separate. Policy remains DRAFT. See
[trusted-local restart composition](trusted-local-restart.md) for invariants and
[operator-saga.md](operator-saga.md) for the
explicit invocation; ordinary Cargo runs ignore the binary proof.

`Kernel::promotion_time` is a trusted-local observation API, not a supervisor or
activation authority. It samples the runtime's existing native BOOTTIME / Apple
continuous-clock implementation after acquiring an IMMEDIATE writer transaction,
retains boot identity and uint64 millisecond high-water in this Store, and commits
its audit before returning time. Reopen includes process downtime. Boot changes
and observed clock regression durably latch uncertainty; no automatic reanchor,
wall-clock fallback or reset API is provided. Unsupported OS samplers fail closed.
Missing anchors cannot be inferred for already activating/probation/rollback work.
A write-ahead pending-check marker commits before sampling; crashes, unavailable
sampling and failed final audit/commit leave it pending across connections and
reopen, refusing further time instead of forgetting uncertainty. Concurrent
observations can conservatively refuse during that pending interval. Only the
owning successful observation clears it; there is no automatic repair/reset API.
An independently retried pending check records at most one generic uncertainty
diagnostic once auditing recovers (not a fabricated crash or regression reason).
Audit failure releases no time and rolls back ordinary anchor/high-water writes,
not this precommitted containment marker. Tests exercise actual
child-process death, independent SQLite connections, uint64 limits, audit failure
and native Kernel reopen. This does not authenticate runtime health or map runtime
logical time, persist probation, or invoke emergency output containment. Future
promotion transitions must sample inside their own exact Store transaction rather
than treating a previously returned `SupervisorTime` as a renewable lease.

PR95 / Accepted ADR0019 establishes the design and component foundation: closed
draft-policy validation, explicit gate artifact authority and a pure probation
reducer. `bind_policy_registry` and
`install_policy` are **trusted-local operator APIs only**, not wire/factory
methods. They retain immutable role/repository metadata and exact deterministic
CBOR revisions in this Store, CAS replacements and atomically audit installation.
Repository bindings are opaque ASCII references (`._:/-` plus alphanumerics),
not URLs. Current target `manage.patch` enrollment/delegation is an additional
eligibility requirement; it does not authorize the administrative caller.

`promotion_installation` exercises restart/idempotency, role isolation,
credential-URL rejection, injected audit failure and competing SQLite-connection
CAS. Policy replacement invalidates unattempted proposals atomically. Activating,
probation, and rollback-required work refuse replacement. Existing probation
limits remain pinned. Operator installation errors are returned, not promotion
rejection receipts. Corrupt/deleted store rows fail closed; there is no automatic
policy repair API.

The trusted-local `Kernel::promotion_request(caller, bytes, authority)` admits
proposals and unsigned promote intents into the same Store. The operator
authenticates `PromotionCaller` and supplies `PromotionAuthority`. Exact request
bytes (up to 64 KiB), actor/ticket context, and receipt are retained under
`(actor, coglet, correlation_id)`. Identical retries return the original receipt
before fresh authorization. Conflicting bytes or context cannot replace it.

Admission takes the State lock, then the boundary lock, then an IMMEDIATE Store
transaction. It verifies current enrollment and exact signed delegation before
and after authority callbacks. Build, signature reference, the policy and ticket
gate union, original-propose approval, and capability/state compatibility are
checked at propose and promote. Authority callbacks under a writer must avoid
shared Authority locks, Store writes, Kernel reentry, and network I/O.

A well-formed promote reserves its operation ID and burns a generation in an
audited transaction. The admission transaction then retains the unsigned
intent, receipt, and transition to `activating` together. Semantic refusals
retain a rejection receipt and audit. A storage failure can leave the original
ID reserved with no receipt, in which case an identical retry returns
unavailable. Reserving a generation can leave legal gaps. `expected_generation`
compares against promotion state, and both counters retain the full u64 range
as decimal TEXT.

`Kernel::dispatch_promotion(target, operation_id, session, authority, signer)`
requires an enrolled Session from the owning hub to the registered device and
an explicit operator-pinned `PromotionBoundary`. Fresh dispatch checks both
original actor/ticket scopes, the original propose approval, current artifact
and executable compatibility requirements, policy, enrollment, and exact
delegation. It commits a one-shot signing claim and audit before calling
`PromotionBoundary::prepare` outside the Store writer and Kernel locks. A
separate writer then repeats eligibility checks, compares actor authorization
revisions, registration, and clock against the pre-sign observations, and
validates the resulting code tree and executable against the approved build.

The final transaction retains the exact signed `manage.patch` bytes (up to
64 MiB), bounded code-only base snapshot, digest commitment, original-scope
request, and transport attempt audit together. A signer error, crash, or
post-sign refusal leaves the signing claim and reserved generation intact
across connections and reopens. The same operation cannot enter the signer
again. An exact admission retry still returns its original receipt. The target
stays `activating` on unresolved signing or transport; recovery of that target
requires separate operator reconciliation.

Unsigned and dispatch-signed metadata carry distinct local storage domains.
Existing signed outbox bytes are preserved. An earlier layout with exact signed
custody and a matching durable attempt can still observe its original receipt.
Historical entries without an attempt and unknown layouts fail closed.
`Kernel::check_promotion_dispatch` is observational and can verify an exact
signed command under current eligibility. It refuses unsigned work and returns
only success or failure.

The bounded driver retains an IMMEDIATE SQLite transaction through each synchronous
transport poll, alongside the State and boundary locks, so independent Store writers
cannot commit revocation between eligibility checking and transport work. A Ready
reply is recorded in that same transaction; Pending releases it before any async
wait. Eligibility and cancellation are rechecked on subsequent polls. The five-second
deadline includes signing. After a durable attempt, later calls can only observe
`hub.receipt` under the original operation ID, target, actor, and ticket.
A cached terminal reply also requires current receipt eligibility. Transport
errors, `not_found`, invalid replies, and timeouts leave the effect unknown.
The Store retains the first queued observation and terminal reply with their
original observation IDs and corresponding audits.

The `promotion_dispatch` tests use encrypted iroh sessions and a production
`DeviceHandler`. They cover a held applied reply, receiver recovery from queued
to applied, Store and audit faults, and original-scope receipt observation.
These are component proofs. Runtime staged/live authority, activation and
rollback remain separate work.

`kernel::promotion::local_applied::AppliedClient` reads retained applied
evidence from the operator-pinned ordinary cogletd Unix socket. It checks socket
ownership, mode and peer UID, binds the reply to the request and expected pins,
and verifies the current and initial signed `manage.patch` records for the pinned
router and target. The daemon attests to its retained receipt and active
executable digest. Historical ref admissions return an unsupported error.
The read-only result preserves the original admissions, scopes, receipt, boundary
and raw reply. The existing explicit
`operator_saga::operator_cogletd_deploy_running_stop_status` test checks the real
compact builder publication's signed bytes and original code/install IDs and
scopes against the Store, with no hub audit from attestation itself. This proof
covers retained install evidence. Health and lease observations are separate
from attestation, and promotion, probation and rollback remain outside this API.

`kernel::promotion::local_health::HealthClient` uses that authenticated attestation
to pin health reads to the same ordinary socket, request scope, daemon and applied
activation. The first accepted sample fixes the producer and clock domain. Each
client retains sequence, cumulative counters and clock high-water marks in
memory and refuses changes of domain. The explicit native operator saga checks
two idle samples for applied code identity, activation and ordering. It exercises
zero-attempt cumulative accounting.

`kernel::promotion::durable_probation::ProbationSupervisor` binds one operation
and device to matching operator-pinned ordinary and reserved Unix clients.
`Kernel::begin_promotion_probation` requires the original outbox, receipts and
current dispatch eligibility. The independently authenticated code attestation
must match the exact signed patch, original scope, and retained terminal applied
dispatch receipt. Fresh enabled-running health starts the probation window. In
the same transaction the Store retains the original policy and applied evidence,
advances the matching target and proposal to probation, and moves the local
live commit from the proposal base to the attested candidate. The operator drives
subsequent `check_promotion_probation` calls at the pinned policy's health interval.
Each observation requires the same target, generation, pending proposal, and live
candidate in probation.

Before reading a producer or sampling time, each check commits a per-operation
pending token. Each check fetches fresh authenticated health, then samples the
native boot identity and continuous clock inside its final IMMEDIATE writer.
Sequence advances strictly, and cumulative counters and the producer clock
high-water marks cannot regress across reopen. Healthy samples require running
code, a clear attempt fence, an enabled output lease, and no pending code.
The enabled-only rule applies to all policies in this slice. Expiry requires a
fresh healthy sample within the pinned timeout.

Failure synchronously requests a closed gate on the reserved socket before
retaining `rollback_required` and the exact acknowledgement. The Store transitions
the matching target and proposal in the same transaction, preserving the live
commit and any existing last-known-good pointer. A refused request or failed
transition write leaves the pending token. If another caller finds a pending token,
it poisons that check, requests the reserved fence, and returns unavailable.
The poisoned token stays pending even when the Store retains a rollback-required
decision. The original owner cannot stabilize after the poison commits. Dropping
a caller's waiter leaves its bounded driver running through the socket deadlines.
An initial claim infrastructure failure (including a busy Store, failed poison
write, or unavailable blocking-work capacity) requests the reserved fence without
requiring another Store operation. It returns the original error after an
acknowledgement, or unavailable if revocation is refused; neither result fabricates
a retained decision or clears an old guard. Semantic pre-admission refusals do
not invoke containment. Admission to the bounded supervisor driver itself can
return resource exhaustion before a check begins; operators must retain their
independent emergency client and schedule supervision within that capacity.

A stable decision clears the pending proposal and atomically appends the full
code tree reconstructed from the original signed patch and retained base. Its
evidence keys identify the original outbox, dispatch receipt, policy and applied
pins, and the qualifying health observation. A separate pointer selects the
latest qualified snapshot for the target. The snapshots provide historical
attested code custody. The optimizer-owned trusted-local in-process
`check_promotion_probation_and_restore` / `restore_retained_lkg` composition now
intersects that custody with a receiver-owned no-pending installed CAS basis,
fresh rollback authority and compatibility, burned higher generation, retained
signed bytes and original receipt reconciliation. Missing or unsafe restore stays
output-fenced with authentic stop acknowledgement; code restore never undoes
private data/world effects or rearms output. See
[`retained-lkg-restore.md`](../../docs/retained-lkg-restore.md) for exact installed
CAS semantics, terminal signing-gap fallback and native/component proof limits.
Existing decision-only observations without a matching probation lifecycle fail
closed. The 64 KiB local frame cap applies to signed attestation evidence.
The `durable_probation` tests exercise UID-authenticated sockets, independent
Store writers and a deterministic clock with scripted producer frames. They
establish component behavior. The native operator saga remains a separate proof.

Named `promotion_admission` proofs cover:
- `proposal_receipt_is_exact_and_survives_restart_without_new_audit`,
  `same_actor_and_id_on_other_target_does_not_alias_receipt`,
  `independent_sqlite_connections_serialize_competing_and_identical_proposals`,
  `simultaneous_distinct_requests_have_one_pending_proposal`;
- `proposal_faults_leave_no_partial_receipt_or_transition_after_restart`,
  `rejection_receipt_is_exact_after_fault_and_restart`,
  `promote_admits_one_exact_unsigned_intent_without_claiming_activation`;
- `admission_faults_preserve_reserved_id_and_leave_generation_gap`,
  `signer_error_preserves_burn_and_exact_admission_receipt`,
  `reservation_audit_failure_does_not_burn`,
  `distinct_kernel_connections_reserve_distinct_generations_and_admit_one_intent`,
  `process_death_after_signing_never_reuses_escaped_generation`,
  `allocator_exhaustion_leaves_no_unsigned_intent`;
- `admission_rejects_a_different_valid_delegation_at_the_same_generation`,
  `admission_checks_canonical_authority_counters_without_narrowing_u64`,
  `admission_requires_fresh_nondecreasing_unix_time`,
  `dispatch_rechecks_expiry_after_preparation_and_keeps_burned_generation`,
  `shared_authority_storage_fault_does_not_consume_request_id`;
- `authority_cas_rejection_rolls_back_proposal_but_retains_receipt_and_audit`,
  `policy_replacement_invalidates_unactivated_proposal_and_audit_failure_is_atomic`,
  `proposal_rejects_wrong_base_generation_policy_and_ended_ticket`;
- `ticket_union_approval_request_binding_and_compatibility_are_independent`,
  `artifact_revocation_during_boundary_preparation_rejects_without_outbox`,
  `optional_unverified_approval_is_rejected_without_secret_in_audit`,
  `admitted_audit_links_verified_build_gate_and_ticket_evidence`;
- `generation_overflow_leaves_proposal_unactivated`,
  `invalid_boundary_bindings_or_bundle_hash_never_enter_outbox`,
  `incompatible_unreleased_outbox_schema_fails_closed_on_open`.

Named dispatch proofs include `promotion_admission_never_calls_signer`,
`dispatch_revalidates_original_artifacts_and_contexts_before_signing`,
`wrong_peer_expiry_and_ended_proposer_are_refused_before_signer`,
`signing_claim_audit_fault_prevents_signing_and_can_retry`,
`post_sign_storage_or_attempt_audit_fault_never_publishes_or_retries_signature`,
`independent_kernel_refuses_in_flight_signing_and_caller_drop_fences_upload`,
`legacy_outbox_is_preserved_and_only_preexisting_attempt_can_observe_receipt`,
and `cancelled_lost_reply_reopens_and_observes_only_original_id`.

The hub unit test
`promotion_admission_commits_while_authority_mutex_held_by_pending_revoke`
uses the same admission fixture, a separate SQLite connection and the real
Authority guard. It observes SQLite writer contention, verifies admission
commits while revocation waits, and checks the original receipt and a fresh
request after revocation.
These fixture authorities prove local storage behavior, not production artifact
verification or native activation qualification.

### Trusted-local emergency producer consumer

`kernel::promotion::local_emergency::EmergencyClient` consumes the existing
ADR-0033/0043 native producer on Unix. The operator explicitly pins the private
socket path, producer UID, principal/actor/target/ticket and the original emergency
stop operation ID. Every call checks owner/mode/type and connected kernel peer
credentials. Provision trusted ancestor directories separately; filesystem checks
are not an authority lease. No remote endpoint, guest authority, new startup flag
or permissive default is introduced.

`revoke()` connects only to the literal `<socket>.revoke` sibling, never falls
back to the ordinary pool and returns a typed closed-gate acknowledgement.
`recorded`, `pending`, `not_opened`, `not_required` and `uncertain` remain distinct;
no revoke result proves that a target is stopped. `reconcile_stop()` uses the ordinary
socket with independent capacity and accepts `stopped` only for the pinned
original operation ID. `none` means no retained obligation, not a stopped claim.
Timeout, refusal and malformed/misbound replies remain errors with uncertain
effect; the client never synthesizes success or automatically resends effects.

Frames are bounded to 64 KiB with a six-second total deadline. Exact typed closed
objects reject unknown/missing/duplicate members, object-form enum aliases,
non-integer versions and mismatched nonce/context/process identity. Shared
unchanged emergency reply vectors exercise the same production decoder; socket
fixtures exercise missing reserved endpoints, unsafe paths, independent client
capacity, bounded replies and ambiguity. Client clones share four slots per
lane; a cancelled filesystem probe retains its slot until its blocking worker
actually exits.

The explicit ignored native selector
`operator_saga::operator_cogletd_deploy_running_stop_status` additionally exercises
the production consumer against a real native `cogletd`: arm a lease for running
code, occupy ordinary workers, revoke through the reserved sibling, retain the
still-running observation, reconcile the original applied stop, SIGKILL/restart
and recover that same stop. Run it with `COGLET_TEST_COGLETD` naming an explicitly
built `native-engine` binary; default package execution does not run it. This seam
is not failed-candidate rollback, physical output/no-disclosure qualification,
automatic supervisor integration or a policy-v0 freeze.

The reusable `sim/coglet_sim/evaluation.py` runs exact rewritten guest bytes with
real cogletd/WAMR and independent replay, returning behavioral pass/fail. Its M2
fixture provenance and unsigned results are **not** authenticated production gate
artifacts or build authority. Durable promotion/ticket/audit receipts, signed-ref
boundary activation, health/emergency-fence producers, rollback integration,
clock recovery, final CI/review/merge and `policy-v0` are still unfinished.

## Local operator configuration (not deployment qualification)

`serve` now starts the production bounded AF_UNIX Handler at
`<state-dir>/operator.sock`. OS credentials must match the service UID, including
for root; the socket retains the exclusive state lock. Framing, capacity,
permissions and stale-entry refusal use the existing driver. No iroh method,
ALPN or TCP listener is added for administration.

The optional trusted startup `operator` configuration is closed JSON:

`serve` requires the configuration itself to be a service-UID-owned private
regular file (mode `0600` or more restrictive), single-link, at most 1 MiB.
It opens the final component without following symlinks and checks the opened
inode; FIFOs, public files, arrays, duplicate fields and oversized inputs refuse
startup before the local listener or bootstrap output. Protect its parent directory
against replacement by other users as well. Existing configs must be made private.

```json
{
  "operator": {
    "uid": 1000,
    "actor": "hub:REPLACE_WITH_PROVISIONED_64_HEX_ID",
    "operations": ["grant.provision", "grant.revoke", "enrollment.window", "enrollment.invite"],
    "max_window_ms": 60000,
    "grants": [{
      "peer": "REPLACE_WITH_EXACT_RUNTIME_NODE_ID",
      "method": "hub.status",
      "target": null,
      "max_expires_unix_s": 1800000000
    }]
  }
}
```

Replace the illustrative identity/expiry values with explicit local provisioning.
The UID must equal the actual service UID; the actor uses the common source-ID
syntax. There are no ticket grants or wildcard peers/methods/targets. Each exact
policy ceiling bounds both grant provisioning and initial invite grants; even an
empty invite needs an allowed peer. Absence of `operator` keeps the listener but
refuses `local-1` admissions; it never derives an actor from the UID. A missing
operation or ceiling denies admission. Configuration operations use the caller's
atomic Store transaction. `serve` also installs the qualified initial-deploy saga
executor for `deploy`, `push`, `stop` and `status`; build operations additionally
require protected `recipes` and current exact downstream authority. See
[operator-saga.md](operator-saga.md) for the executed real-iroh mock/runtime matrix,
explicit binary and privileged proofs, and initial-deploy-only limits.

`grant.provision`, `grant.revoke` and `enrollment.invite` accept `"hub.rpc"`,
with a null target only; a ceiling names it the same way. `grant.provision` changes an enrolled peer and never enrolls one: a new peer
joins through `enrollment.window`, `enrollment.invite` and `hub.enroll`. A
revoked peer gets no invite until `peer.allow` lifts the revocation.

The top-level `"allow_dynamic_enrollment": true` lifts the peer and method
ceilings for every operation above. To bound it, also set the top-level
`dynamic_enrollment_grants`, at most 64 exact entries:

```json
{
  "allow_dynamic_enrollment": true,
  "dynamic_enrollment_grants": [
    {"method": "device.register", "target": null},
    {"method": "hub.rpc", "target": null}
  ]
}
```

Peers that no `operator.grants` ceiling names can then get only these grants;
named peers keep exactly their own ceilings. An empty list allows no grant, and
without `allow_dynamic_enrollment` the list has no effect. `grant.revoke` is not
bounded by it. Absence of `operator` keeps the listener but
refuses `local-1` admissions; it never derives an actor from the UID. A missing
operation or ceiling denies admission. Configuration operations use the caller's
atomic Store transaction. `serve` also installs the qualified initial-deploy saga
executor for `deploy`, `push`, `stop` and `status`; build operations additionally
require protected `recipes` and current exact downstream authority. See
[operator-saga.md](operator-saga.md) for the executed real-iroh mock/runtime matrix,
explicit binary and privileged proofs, and initial-deploy-only limits.

To allow whole-peer retirement, explicitly include `"peer.revoke"` in
`operator.operations`. This authorizes the configured service UID to revoke any
peer, independently of the exact grant ceilings above; existing configurations
without that operation continue to deny it. A `local-1` request uses
`"op":"peer.revoke"` and the closed `"params":{"peer":"RUNTIME_NODE_ID"}`.
An applied receipt returns `"result":{"peer":"RUNTIME_NODE_ID"}` only after
committing the existing kernel revocation and detaching/closing active sessions.
Unlike `grant.revoke`, it retires the whole peer and blocks further enrollment.
This operation is idempotent but does not retain an operator receipt for replay;
a lost response can be retried to enforce the same revocation.

To recover a revoked peer, explicitly include `"peer.allow"` in
`operator.operations`; `"peer.revoke"` does not imply it. A `local-1` request uses
`"op":"peer.allow"` and the closed
`"params":{"peer":"RUNTIME_NODE_ID","grants":[...]}`, with at most 64 grants of
the `grant.provision` shape for that same peer. Every grant must be within an exact
policy ceiling, and the peer must be named by one even when `grants` is `[]`
(dynamic enrollment lifts both limits). `peer.allow` also accepts `"hub.rpc"`
with a null target, in the request and in a ceiling.

An applied receipt means the revocation fence is cleared, the peer is enrolled
again and holds the listed grants. Scopes, delegations, invites, mail routing,
the device registry entry and purged private attachments are not restored, so the
peer reconnects and registers its device again. A peer that is neither revoked nor
enrolled is refused: new peers still need an invite. For an already-enrolled
peer, only an exact retry matching every stored grant's method, target, expiry
and generation is accepted (order does not matter). Empty or narrower lists,
additional grants and changed grant versions are refused without changing
authority; use `grant.revoke` / `grant.provision` or revoke the peer before a new
recovery. This preserves grant generation and tombstone protections. No operator
receipt is retained for replay, so a request resent after a later `peer.revoke`
allows the peer again.

### Bounded attach provisioning (ADR-0047)

The independent optional top-level `observation` config enables only `local-2`
`manage.read` / `manage.tail_log`; it does not require or grant any `local-1`
operation. Its closed fields are `uid`, `actor`, `quota_bytes`, `max_workers`,
`mappings`. Each mapping has exactly `device`, `target`, `read_paths`, `tail`,
`max_expires_unix_s`. Supply actual node/coglet IDs, an explicit non-ticket actor,
exact canonical `/data/...`, `/logs/...` or `@step/N` paths, an independent tail
boolean and an exclusive trusted-clock expiry. UID must equal the service UID;
worker count is 1..16 and quota is at least one worst-case encoded result and at
most 256 MiB. An illustrative mapping shape (not usable credentials) is:

```json
{"observation":{"uid":1000,"actor":"coglet:PROVISIONED_64_HEX_ID",
"quota_bytes":16777216,"max_workers":4,"mappings":[{
"device":"RUNTIME_64_HEX_NODE_ID","target":"coglet:TARGET_64_HEX_ID",
"read_paths":["/logs/stdout"],"tail":true,"max_expires_unix_s":1800000000}]}}
```

Register the exact target/device with its signed delegation first (`coglets` in
the same startup config, or retained registration). Startup installs the exact
mapping and non-ticket scopes before exposing the socket. Enrollment, downstream
method grants/delegation, device path policy, kill switch and fresh authority
still independently apply; this config is not an enrollment or runtime grant.
Changing/removing mappings atomically retires affected private results; omitting
`observation` explicitly retires all this service UID's retained mappings before
listening. Original ID/receipt tombstones survive and purged IDs never resample.
Use a fresh ID only for a new observation. Restart keeps committed results, while
unfinished prior-epoch reads fail unavailable without dispatch. No implicit guest
step, pause, start, write or event is part of attach.

`observation_startup` qualifies binary protection/provision/retire; CLI `operator`
tests qualify actual CLI → Unix socket → reference Service → encrypted iroh →
production DeviceHandler, real native WASI log bytes, original retries and runtime
historical-path denial. Those handler tests do not claim daemon death/restart or
forced-cancellation scheduling; the retained daemon-tail target is separate.

### Conversation ingress (ADR-0058, `local-3`)

Only the installed Work host serves `local-3`, and only in a build with
`installed-work-host,private-ownership-foundation`. The hub daemon's
`operator.sock` refuses it. The `hub-work-host` workflow builds that pair and runs
the `coglet-hub` tests with it on `main`; label a PR `hub-ci` to run it before merging. The protected host configuration takes one optional
`conversation` object, which a trusted local admin writes:

```json
{"conversation":{"socket_dir":"/var/lib/coglet/conversation","uid":1000,
"owner":"coglet:OWNER_64_HEX_ID","source":"surface:DEDICATED_64_HEX_ID",
"actor":"PROVISIONED_ACTOR"}}
```

`uid` must equal the service UID and `socket_dir` must be an existing mode-0700
directory that it owns. The socket is `conversation.sock`. No operation creates
or changes the mapping, and without it there is no socket. `owner` is a dedicated
installed coglet whose runtime target pins the Babybear messaging catalog.
`source` must not be a device, a peer or a Work target source.

`conversation.send` takes `kind` (`messaging.chat_message` or
`messaging.chat_send`) and `payload`. An `applied` receipt means the event was
recorded in the owner's WAL. It does not mean processed or delivered. Retrying
the same operation ID returns that receipt without a second admission. A send
the owner refuses for about one second, for example an invalid payload or an
unresolved step, ends `failed` with `permission_denied`; that receipt is final,
so send again under a new operation ID.

**What keeps a queued send.** The host records its grant for the source in the
owner's WAL. A queued event that no step has attempted survives a host stop,
restart and a replaced source session: the next session resumes the same grant
epoch and expiry. It is still discarded when a newer grant epoch is installed
for the source, the grant is killed, the owner binding changes, or the grant
expires. A reboot fence (ADR-0070) discards it too. Resuming never extends the grant. It lasts 365 days, and the host
starts a new epoch only when none is current, so restart it after expiry. A
discarded event is not re-sent: send it again under a new operation ID and a
new `request_id`. A `chat_send` that reuses an admitted `request_id` fails with
`permission_denied`. Disconnect still revokes everything else the session held;
only the queue and its grant outlive it. A host started without `conversation`,
or with another `owner`, `source` or `actor`, discards the old grant and its queue during
recovery, before that target can run. A target that is no longer pinned is not
opened, so its queue is held: pinning it again with the same mapping before the
grant expires resumes it, and with any other mapping discards it. Starting
without the mapping is also how an operator clears a full queue: until then it
refuses new sends and other events for that owner. The
host's heartbeat runs a queued event only if the owner is started and its pin
has a `native_schedule`; otherwise the event stays queued.

Admission records the service UID as person `service-uid:UID` and peer
`unix-peer-uid:UID`, and this host as node `device:ID`. None of these names a
human or a paired device.

Send receipts are never evicted. The owner admits at most 4096 sends over its
lifetime, and `operator_operations` holds at most 4096 records.

`conversation.reply.get` takes the `request_id` of a `messaging.chat_send` and
returns `receipts` and `messages`, each with at most one entry. Both are empty
while the request is unknown or still queued. The host produces them from the
owner's WAL when asked; it admits no event and stores nothing.

- The receipt is a `messaging.chat_receipt`. `delivered: true` means a committed
  step of the owner coglet consumed the send. `false` means the event left the
  queue without one, or was never queued because the owner does not subscribe to
  `messaging.chat_send`. Neither says that a person or a chat network received
  anything.
- To answer, the owner coglet writes one `messaging.chat_message` as JSON to
  `/data/conversation/replies/<request_id>.json`. The host returns it only if it
  has exactly the catalog fields, the same `network` and `conversation_id` as the
  send, ids of 1 to 256 characters and at most 16384 bytes of text. The receipt
  then carries its `message_id`.
- A reply file passes the private read gate: if its step also depended on input
  of unknown origin (an external boundary change or an unclassified file), the
  whole read is refused. It is also refused while the owner has an unfinished
  step or staged change, so a client retries `permission_denied`. Bound those
  retries: a refusal for unknown origin is permanent and hides the receipt too.

Tool updates are not returned. A `messaging.chat_message` sent by the client has
no `request_id`, so it gets no receipt.

If the configured Work peer ends and `conversation` is set, the host closes its
Work listener, logs the reason and keeps serving conversation until the host
stops it, which includes its hub session ending. Restart it to resume Work.

New installations keep shared Authority tables in `kernel.db`. Any existing
`authority.db` entry fails startup with an explicit offline-migration requirement,
before creating replacement state; there is no automatic migration or deletion.
Configuration, terminal receipt and audit use Store's **exact caller-owned SQL
transaction**, under State → boundary → Authority locks. Shared Authority methods
never independently commit from inside it. A failed effect rolls back before a
semantic failure receipt is retained. Storage/audit failure leaves the admitted
queued receipt available for identical retry, rather than claiming no admission.

Grant revocation retains a strictly higher-generation, expired tombstone. Current
transport polls recheck exact Authority under State → boundary and are woken after
commit; a blocked real-iroh write is reset. Old provision IDs/generations do not
resurrect the grant. Peer grants do not implicitly provision actor/ticket scopes.
The health-generation index changes in the same transaction; incompatible pending
health invitations are refused rather than corrupting the first invite.

Window configuration and hash-only invitations write through that same transaction.
Monotonic liveness is staged under the Authority lock and published only after the
receipt/audit commit. Invites are bounded to their referenced window, one-use and
expected-runtime-bound; no plaintext enters storage or audit. Replacement/close
clears old liveness. Restart never reconstructs it, and retrying an old applied
window/invite returns its retained receipt without reopening it.

Named production-seam proofs in `operator_service` cover socket configuration,
actual lost-reply retry, missing mapping/local-policy denial, hash-only retention,
restart/expiry/close, configuration+receipt+audit rollback and grant tombstones.
`operator_startup_socket_uses_explicit_service_actor` exercises the real binary.
`hardening::operator_socket_revocation_resets_blocked_real_iroh_write` observes a
code-1 stream reset after a socket revoke. The privileged Linux negative is explicit:

```sh
cargo test --test promotion --locked -p coglet-hub  -- operator_peer_process:: --ignored --exact operator_peer_uid_nonowner_subprocess
```

It requires passwordless sudo to launch a genuine root client against an ordinary
service UID, verifies credential rejection despite DAC bypass, and includes the
same request under the owner UID as a positive control. Both privileged test/helper
are ignored in ordinary portable runs; their skipped presence is not this proof.
The remaining ADR deploy saga and runtime/mock lifecycle matrix belong to the
integration producer, not these configuration tests.

## Local fixture controls (not production)

Enable `coglet-hub/test-controls` explicitly in the test launcher's Cargo
configuration; it forwards to `coglet-proto/test-controls`. Defaults remain empty.
`Kernel::test_invite(peer, secret: String, ttl, grants).await` provisions the
supplied 64-lowercase-hex secret through the same Authority storage and kernel
health-generation policy as `invite`. `Kernel::test_close_window().await` closes
the real Authority window. Both use the existing bounded blocking executor.
No startup flag/config field or remote method enables them.

After `open_window`, use `"11".repeat(32)` for the unchanged enrollment fixtures.
For expired invites choose a short positive TTL and wait past expiry before
connecting. For a closed window, provision a live invite then close it. For
already-used fixtures redeem once through enrollment first; for wrong-node
fixtures provision against another actual peer key. Use a fresh isolated state
directory per case. Never translate incoming tokens or provision via SQLite.

```sh
cargo test --test integration --locked -p coglet-hub --features test-controls  -- test_controls::
```

## Opt-in receiver poll plumbing (not private qualification)

`SessionInbox::with_fence` drives the actual `Session::request` future through a
trusted-local `InboxFence` on bounded blocking execution. Each `hub.inbox`,
original-ID `hub.receipt`, and paginated `manage.read` poll enters the fence anew;
Pending releases the writer before waiting. Four slots are shared by clones and
retained inside uncancellable blocking workers, including final-return checks.
Caller cancellation/deadline is checked after writer acquisition before I/O.
Refusal/drop destroys the actual request future and uses its shared transport
reset/stop guard; already queued bytes remain uncertain, never presumed undone.
After local receipt/line decoding, a separate current gate checks the original
ID/target/actor/ticket before returning success, a present line, or absence.

The fence implementation must bind exact requests, rederive all current authority
and fresh clocks under the sole Store writer, keep refusal sticky, and recheck
Ready before retention/return. No scoped-memory fence implementation, provider
transport, service wiring, or grant is supplied by this API. The ordinary
constructor remains unchanged; installed private ingress and private Work links
remain refused. The `session_inbox` integration target uses actual encrypted
Session requests with a test-owned SQL fence, including multipage scope controls
and peer-observed code-1 STOP during a paused reply after revoke, timeout or caller
drop. The internal `session_inbox::fenced::tests` controls cover blocked-worker
capacity and post-writer cancellation/deadline. These are transport/component
proofs, not compiled memory, private recovery, provider or live-host acceptance.

## Opt-in fixed-origin local gateway (qualification incomplete)

`serve` accepts an optional closed `gateway` object (typed fields are documented
by `gateway_worker::Settings`). Absence creates no gateway task/database. This
supports one current ordinary ABI 1.0 origin with an immutable local contract
profile (surface-0.1 by default, surface-0.2 only when explicitly pinned),
one enrolled device and one dedicated
non-ticket sender actor. The operator must already own/run the receiving daemon,
provision its exact grants/delegation and supply its existing private Authority
file, readiness Unix socket/UID, immutable origin tuple, generations, explicit
budget/route/pricing/output bounds and exact AWS secret mapping. No daemon is
launched. The pool is literal-loopback HTTP only, OpenAI-compatible text API;
there is no fallback/retry/cache policy enabled.

One blocking worker waits for actual Service enrollment/selection, pins that
Session/token, queries readiness with channel binding, reads bounded paged
`@step/N` committed records in chain order, durably binds requests, and pumps the
existing driver. An absent next step is idle; unsupported records, authority loss,
replacement, uncertain claims or conflicts stop the worker for operator recovery.
Restart revalidates from step zero and never automatically resends uncertain work.
SIGINT and operator listener failure stop/join the worker. Worker failure also
stops the daemon with a static error, rather than leaving a silently inactive
configured gateway. The dedicated actor must differ from the router's ordinary
`hub:<node-id>` sender and have no other sequence producer. The local operator
must preserve that exclusive assignment across other processes; StateLock only
serializes this host state directory. This host owns its durable driver sequence.
A stopped former producer may have admitted that actor's messages before startup:
validated committed inbox snapshots provide a sequence floor for those messages.
This does not discover later/uncommitted inbox appends: the operator must quiesce
that producer and commit its final input before activation. No concurrent transcript
producer or second sequence owner is authorized by this fixture or API.

The entire versioned host configuration and hub identity are permanently pinned
in the same gateway SQLite ledger before waiting for enrollment. Identical
restart is allowed; a changed origin, sender, provider, secret reference, pricing
or budget refuses. Changing the origin's contract profile also refuses; this is
not an upgrade path for an existing ledger. Existing surface-0.1 policy encoding
is unchanged. Retained unpinned ledgers refuse adoption. There is no policy
migration or reset command here. UPDATE, DELETE and INSERT OR REPLACE cannot
replace the retained pin. The policy contains opaque references, never fetched
secret values. Startup validates pool URL, pricing and secret-reference policy
without constructing a blocking HTTP client or accessing a secret. Record reads
recheck the boundary for each page, cap each page at 64 KiB and the whole record
at 16 MiB with a sixty-second aggregate read allowance (including per-page
readiness work) and a three-second per-page transport timeout. The receiver
reuses one immutable committed record's JSON allocation across pages, retaining
at most 16 MiB of allocation capacity; larger records retain the prior uncached
read semantics. This cache contains no authority or current snapshot metadata
and starts empty on reopen. Every page still checks the live boundary.

The provider now checks live Session/token, channel-bound readiness and current
SQL authority inside the actual pre- and post-secret callbacks, in that order.
`gateway_dispatch_guard` exercises the callback seam against real local TCP and
independent SQL revocation. The two `actual_host_pool_fences_*` controls run the
production Boundary/Pool with a real encrypted selected Session and synthetic
Unix readiness: detach and a changed readiness process pin during a held secret
both refuse before HTTP. These remain component controls, not native configured
worker qualification. `gateway_startup` exercises actual
serve-process idle wait, socket responsiveness, SIGINT/join, same-policy restart,
policy-refusal process exit and invalid startup policy.

The explicitly selected runtime selector
`configured_host::product::configured_compiled_product_retention_success_error_timeout_restart`
requires a separately built `COGLET_GATEWAY_HOST_BIN`. It uses the pinned compiled
Baby Bear shadow guest, production `serve` and `cogletd`, fake dispatch-time AWS
and real local TCP. Its finite scope is a stopped-producer handoff, success/401/
partial-response timeout, retained original inbox receipt, two-process reopen and
provider-disabled native replay after explicit operator-driven reply consumption.
Timeout requires a reconciliation exit, never a fabricated terminal reply; the
native peer's corresponding transport-close exit is distinct from SIGKILL.
Raw/decoded retained-file controls do not establish natural product `/logs`
content, a Git store, concurrent transcript ingress or live deployment. The
separate `configured_host_native_success_restart_exact_inbox` WAT control uses
its existing real `Host::log` call as a nonempty `/logs/events.jsonl` positive
control, scans decoded committed trace-record files and stable retained raw/hex
streams, and checks identical logs/record after restart. It does not manufacture
product logs or claim a settled trace receipt for a pending WAT step.

The additional explicit selector
`configured_host::product::configured_compiled_product_with_current_memory_git_retention`
requires `COGLET_MEMORY_SYNC_FIXTURE_BIN`, built with
`cargo build --locked -j2 --manifest-path coglets/memory/runner/Cargo.toml --example brain_sync_retention_fixture`
into a separate private target. That synthetic helper uses the production
`brain_sync::sync_read_only` file transport. Its fetched public seed is the exact
seed installed in the pinned product before the committed request. Before and
after gateway/runtime restart, the same in-memory dispatch canary is passed over
stdin (never argv) to fresh helper processes: scan raw Git files and every
uncompressed object before/after local repacking, with same-stream raw/hex
positive detection probes, public seed/blob coverage, unchanged upstream
refs/object inventory and a separately rejected push instrumentation control.
This is the current external memory Git mirror, not the removed runtime GitStore.
No natural product `/logs` content or production import/export authority is claimed.

This is not shipping-qualified: actual configured-worker -> native runtime ->
synthetic pool success/revoke/restart, held-secret real Session/readiness loss,
product log coverage, composed canary, independent review and CI remain gates.
Do not enable with private data until qualified.

## Installed-target builder publication (trusted-local component only)

`Candidate::sign_and_retain` remains initial-only: absent base and positive
reserved generation, with unchanged initial intent/retry semantics.
`Candidate::sign_installed_and_retain` separately consumes a protected
`StagedCodeSnapshot`: the full relative `/code` path → lowercase hex map, its
ADR-0035 tree hash, and generation high-water. The snapshot is the authoritative
**staged tip**, not a live status/commit inference. The request base must match
that tip and its already reserved generation must strictly exceed the watermark.
This API does **not** allocate or guarantee generation reservations; callers must
use the existing reserved generation and protect snapshot provenance themselves.

Publication emits sorted differential writes and deletions to the complete new
candidate tree, preflights through `Patch::prepare` against the supplied files,
tip and watermark, then rechecks current publication authority before signing.
Paths/hex/hash, snapshot serialization (1 MiB), final metadata (1 MiB) and patch
encoding (64 MiB) are bounded. Empty diffs refuse rather than invent a write.
The full base snapshot/high-water is bound into installed intent and retained as
reproduction evidence alongside exact signed bytes and audit in the existing
Store transaction. No second database is introduced. Same-ID changed snapshot or
watermark conflicts; exact retained retries do not renew authority.

The protected local snapshot is **not runtime attestation or dispatch authority**.
There is no admission, supervisor, network/dispatch or lifecycle integration here,
no hot-apply/native replay qualification, and no `policy-v0` claim. R3's existing
admission binds a base field but this builder has no installed-target R3 replay
qualification; installed R3 publication fails closed rather than reusing initial
proof. Initial R3 behavior is unchanged. Focused coverage is in
`tests/build_installed.rs`, reusing unchanged shared build fixtures.

## Build and tests

```sh
cargo fmt -p coglet-hub --check
cargo test --locked -j 2 -p coglet-hub
cargo clippy --locked -j 2 -p coglet-hub --all-targets -- -D warnings
python3 crates/coglet-hub/run_conformance.py
```

The last command drives **10 unchanged `conformance/hub2/event-*.json` cases**
through the shared language-neutral harness and a test-only stdio/iroh adapter.
Every request crosses an actual encrypted Session into this Kernel. The adapter
also reopens the durable store and checks admitted event/audit counts before the
last reply. The runner refuses skipped/missing/failed cases. Neither fixture
bytes nor ALPN requests are rewritten. This is the **event-kernel subset only**,
not full hub, scheduler, Git, device-runtime or mock conformance. All fixture
seeds/provisioning are confined to the example, never the production binary.

Startup config is a closed JSON object with `peers` (device, grants) and `coglets`
(Registration) arrays. State is private to the operator. On serve, stdout is an
explicit local bootstrap descriptor containing public connection info and
fresh invitations; **redirect it into a private file, not logs**. Windows default
closed when no peers are configured, otherwise bootstrap enrollment lasts 60s.
Revocation/provisioning are local Kernel APIs. Restart closes old invite windows.

## Recovery and local adapters exercised

- Action attempts reconcile `hub.receipt` in the exact original actor/ticket/target
  scope, never replaying an ambiguous action. Unknown effects have a durable
  `unavailable` result with explicit details; applied/queued receiver receipts are
  returned as receipts, not invented action-accepts. Concurrent live duplicates
  are backpressured rather than racing receipt lookup before remote admission.
- A short synchronous fence covers each transport-future poll. Revocation and
  ticket termination share that fence, wake/cancel pending dispatch, and never
  wait for a peer's network reply. A real-wire test stalls A while dispatching B,
  admits an outcome which overtakes accept, and revokes A within bounded time.
- Permanent exact actor/ticket tombstones cancel retained unapplied deliveries
  transactionally with audit. Already attempted effects cannot be undone.
- Registry provisioning first commits an audited exact intent. Registry/audit
  failure is fail-closed and repaired by an identical retry after restart; malformed
  initial proofs cannot poison an identity. `recover_registration` is an explicit
  local operator API for a strictly higher signed delegation generation when the
  pending proof expires. It cannot change device/policy, audits approval before
  Authority changes, and survives repeated crash/expiry gaps. It is never automatic.
  Authority remains the binding owner.
- Shared Authority and exact actor/ticket policy are rechecked before every
  transport poll on a separate bounded blocking executor (no SQLite on the reactor).
  Expiry/clock loss also wakes stalled dispatch through a bounded 25ms check;
  revocation/control retain independent executor capacity. Buffered cancellation
  consumes the landed shared Session reset guard and is tested below.
- A late matching authenticated outcome remains admissible after a locally
  persisted unknown-effect observation; uncertainty never becomes a fake runtime
  rejection. Original observation bytes remain stable and outcomes dedupe normally.
- Initial private speech sources are exclusive to one registered/pending coglet;
  another registration/subscription cannot widen owner-only visibility.
- Accepted health uses a hub-local monotonic timestamp, not peer uptime. Status
  degrades after 30 seconds, disconnects on final transport loss, and boots
  disconnected. Tokens distinguish concurrent/replacement connections. Cleanup
  has reserved bounded capacity, so bulk request saturation cannot drop it.
- Trusted local `event_deliveries`/`ack_events` expose stable target-scoped tokens;
  ack is permitted only after the consumer's durable commit. Action outcomes are
  retained/deduped for the identity lifetime, independently of queue consumption.
- The binary now holds an exclusive state lock and publishes a fully fsynced key
  through atomic rename. A subprocess smoke checks serve startup, concurrent-owner
  refusal, SIGINT shutdown, and stable-identity reopening.

## Hardening and trusted runtime adapter

PR57's shared reset-on-drop guard is now consumed without proto changes. Real
QUIC tests exhaust all 16 incoming bidi credits (blocked open), and constrain
send/stream receive windows to 1 KiB while sending a 200 KiB action (blocked first
write). Tests observe code-1 STOP/reset, not merely cancellation of a Rust task:

- `blocked_open_cannot_send_after_ticket_end_or_caller_abort`
- `blocked_first_write_resets_on_abort_ticket_revoke_deadline_and_clock_loss`
- `ticket_end_during_live_reply_wait_resets_and_survives_restart`

New sends must use `dispatch_action_with_clock`: a **trusted local adapter**
supplies a bounded, nonblocking callback returning fresh logical time in the
receiving runtime epoch of the retained envelope. Return `None` when that epoch
or mapping is no longer verifiable (including receiver restart). No wire clock
sync is invented, no Unix expiry is translated, and no sampled time is persisted
as a lease. The callback must not reenter the Kernel. Missing/lost time and
`now >= mapped_deadline` fail closed, both before attempt marking and immediately
after blocking Authority checks before each transport poll. A pre-I/O refusal
leaves the retained action unattempted. After an ambiguous attempt, only original
scope receipt reconciliation is allowed; this may proceed after the action
expires. `dispatch_action` without a clock is therefore recovery-only, not a
way to send new actions. The receiving runtime still owns final admission;
reset cannot undo bytes/effects already delivered. This is local policy enforcing
`spec/hub-protocol.md` lines 356–372, not an alternative remote authority.

Named deadline/mapping regressions:

- `new_dispatch_requires_live_runtime_clock_before_attempt_marking`
- `deadline_admission_is_exclusive_and_lost_clock_never_marks_attempt`
- `mapping_absence_overflow_and_restart_never_create_or_remap_intent`
- `grant_expiring_during_delegation_check_is_denied`: re-intersect the shared
  Authority grant at the later clock sample owned by delegation verification.
  The two Authority APIs are not an atomic lease; the kernel's poll/control fence
  and receiving-side authorization remain necessary.

The restart/negative matrix includes
`cancellation_audit_failure_rolls_back_ticket_reply_and_live_fence` and
`queued_failed_cancelled_receipt_finalization_survives_restart`. Queued receipt
observations remain nonterminal/reconcilable after reopening; failed/cancelled
receipts are durable and cannot be replaced by a stale queued observation.
`queued_receipt_cannot_mask_committed_ticket_end` retains the deterministic
commit-before-finalization race. Real-network fixtures in the two-device test
binary serialize against one another to avoid unrelated fixture fsync/crypto
contention; each existing 500 ms control assertion is unchanged.

This is still the event-kernel subset and local action-adapter hardening, **not
full action/scheduler/Git/runtime/mock conformance**. Final independent exact-head
review, green CI, merge and this card's final review handoff remain landing gates.

Full scheduler/Git/reference+mock integration stays with the producer-split owners
listed in `crates/coglet-proto/README.md`; do not duplicate their transport state.

## Local initial-deploy coordinator

See [operator-saga.md](operator-saga.md) for protected recipe configuration,
original-child receipt recovery, real-iroh lifecycle qualification and its named
test matrix. Installed-target activation remains outside this initial-deploy slice.

