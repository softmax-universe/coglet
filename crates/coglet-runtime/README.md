# Runtime core and native surface service

Installed router pushes activate at a serialized runtime boundary, preserve
private data and reconcile the original push receipt across daemon crashes.
See [installed push qualification](installed-push-qualification.md) for custody,
named tests, native/default distinctions and finite storage bounds.

Expected original origin/catalog admission precedes torn-tail repair under the
same original WAL lock through the receiver-owned service. See the
[supported recovery seam and named tests](docs/wal-recovery.md); a separate
consumer preflight/open cycle is not equivalent custody.

This crate is **not yet an M1-qualified runtime**. The current library provides:

- arrival-ordered bounded batching (`Router`);
- validated snapshot overlays with guest mount restrictions;
- a transactional host for mock `emit`, `timer`, `llm`, and `log` imports;
- independent host return calculation, lifetime effect IDs, atomic guest rollback;
- canonical ABI step records and input-driven mock replay (never output injection);
- an exclusive, fsynced, checksummed WAL with partial-tail recovery;
- a durable coordinator that persists event admission and step consumption together.
- persistent pending timers, due-wake queueing and causal one-shot consumption;
- pending actions and terminal receipt boundary validation, preserving lifetime IDs;
- deterministic heard-state validation, monotonic alignment and reserved path protection;
- trailing boundary seals (including zero-step exports) and offline boundary replay.
- shared binding-checked surface negotiation, bounded replies and health/inactivity;
- real embedded C ABI and Linux/Apple UID-authenticated private Unix socket framing.
- pinned operation-schema selection, capability replacement and grant/resource checks;
- opt-in digest-pinned local trusted extension catalogs, single-owner routing and
  original read/result bindings (see [provisioning and qualification](trusted-extension-catalog.md));
- one-time clock translation and complete deterministic act bytes fsynced before exposure;
- durable bound-surface admission/outcomes, terminal dedup and staged inbox boundary mutations.
- lease-scoped private event routing with durable shared surface sequence/clock highwaters;
- bounded caller-scoped native reads, timeout/late-reply fencing and revocation purging.
- Linux boot-identity/BOOTTIME and Apple boot-session UUID/continuous-time clocks persisted in the WAL;
- service-backed socket and C ABI dispatch pumps, ordered by committed calls;
- automatic same-envelope reconciliation after native reconnect and WAL reopen.
- durable speech capture start/revision/end fencing and provider call deduplication.
- native runtime-issued owner heard reads with durable pre-reasoning barriers,
  conservative M-D spans and journaled runtime.heard boundaries (see [live-heard.md](live-heard.md)).

`Runtime::from_fixture` and `MockEngine` implement the data-only engine seam in
`conformance/abi/README.md`. Scripted engine usage is not a real Wasm measurement.
The mock seam remains for fixture execution. Opt-in `native-engine` connects
the shared `coglet-engine` API to transactional `StepHost` imports and the
qualified WAMR interpreter. It is a bounded, real-Wasm route, not full ABI
qualification: restricted WASI preview1 file imports use the `coglet-fs`
step overlay with `/code`, `/data` and `/logs` preopens. Forbidden imports
still fail admission; no ambient host filesystem is exposed.

## Finite router-service adapter composition

`cogletd --router-service` accepts optional `adapters: [AdapterConfig, ...]`
(maximum eight). Absent or empty retains the optional legacy `adapter` path;
a nonempty list and legacy `adapter` together are refused. Rust `DeviceConfig`
and `DeviceHandler::new` retain their shape/signature. Explicit composition uses
`DeviceHandler::new_with_adapters(config, authority, validator_path, clock, adapters)`.
`AdapterConfig` adds optional `grants: Option<Value>` (Rust literal callers set
`None` for legacy policy); the JSON object stays closed to unknown fields.

Each record contains `socket`, `binding`, `uid`, `coglet` and optional `grants`.
The binding file must be a closed object naming exactly that target, not multiple
permitted guests. Targets must be locally pinned; target IDs, canonical socket
paths and adapter surface identities must be distinct. All bindings and paths
are validated before recovery drivers/listeners, and the parsed binding is
retained rather than reread by a later listener thread. Kernel peer UID admission,
per-target RuntimeService, original WAL/SQL custody, catalog/profile checks and
producer output gates are unchanged. This adds no remote registration or grant.

Effective grants are the bound adapter's explicit grants, else the legacy
singleton only for its original owner. Owner IDs are never rewritten and policy
is never borrowed from another target. The selected grants enter immutable
install identity. Nonempty composition preflights every retained installed policy
before recovery; changed grants fail the whole daemon before socket exposure,
and identity admission is repeated under the original WAL's recovery custody.
Legacy single-adapter behavior does not honor its new optional `grants` field.
Producer-profile gates remain independent per target and boot closed on restart.
Unresolved original emergency-stop obligations still refuse a new output lease;
composition does not clear them or invent a successful physical outcome.
The existing required Linux `device_lifecycle` CI target includes all named
composition tests; Apple executes their standalone integration target.

Requirement-to-test matrix (operational tests require `native-engine`):

| Requirement | Named test |
| --- | --- |
| Finite 8/9 boundary, owner-only fallback, empty legacy path, no listener side effect | `device::device_adapters::tests::eight_local_bindings_admit_without_listeners_and_ninth_refuses` |
| Two distinct real Wasm guests, signed install/start, one daemon, independent socket/WAL, SIGKILL/restart without fresh start, original receipts and conflicting IDs | `two_native_adapters_signed_install_sigkill_resume_and_startup_refusals` in `tests/multi_adapter_daemon.rs` |
| Malformed/duplicate/foreign/mismatched binding refusal, unknown fields, owner-policy mismatch before any observed adapter socket | same daemon test (including changed policy on the last recovery target and byte-identical WALs) |
| Independent physical output leases and both boot-closed after real restart, real guest emits and recovered journals | `two_native_targets_independent_output_leases_and_boot_closed_restart` in `tests/multi_adapter_daemon.rs` |
| Ordinary (no producer profile) routing publishes new actions from both recovered guests without a new start; exact new journal/dispatch bytes | `two_native_targets_publish_new_actions_after_sigkill_without_profile` in `tests/multi_adapter_daemon.rs` |

These operational targets run on Linux and macOS, not iOS. They are separate
from frozen negotiation corpus/C-pointer qualification. The native positives
exercise two guests, not eight concurrently; eight is a local admission bound.
Socket-absence refusal observations are sampled, not syscall tracing. After
SIGKILL the test supervisor removes only its exact reaped child's stale sockets;
automatic daemon socket reclamation and physical household effects are not
claimed. This is neither product activation nor completion of M4.1.

## Installed patch basis (trusted-local embedding only)

`DeviceHandler::installed_patch_basis` returns a receiver-created, non-deserializable
`InstalledPatchBasis`: complete relative code files/tree, original applied provenance,
current applied generation, and a separate witnessed SQL receiver high-water. The
embedding owner must authenticate its operator and exact actor/ticket scope; supplying
those strings is not authentication. Current manage-patch grants and delegation pins
are checked under the Authority SQL writer before both history authentication and
final coordinator/WAL observation. Both patch and historical Git queues, unresolved
attempts, changed history, unhealthy storage, and missing applied patch provenance
refuse disclosure. The in-process blocking executor retains a bounded permit even
when its asynchronous waiter is dropped.

The preinstall `PatchStore::staged()` row is never the installed live basis. A
snapshot is not a generation reservation or dispatch lease: a new generation must
exceed the applied/receiver floor AND the router's burned allocations, and signing
and receiving still require fresh authority and the normal base/generation CAS.
The ordinary policy-local methods and 64 KiB frames are unchanged. This API does
not provide separate-process daemon access, automatic rollback, or full M3
acceptance. Installed R3 additionally requires the Router crate’s
[trusted-local Optimizer host](../coglet-hub/optimizer-operator.md); a basis alone
is never build or operator qualification. The `installed_basis` integration tests
exercise actual signed receiver operations and exclusive WAL reopen in-process;
they do not claim cross-process producer or native guest execution qualification.
The separate [trusted-local restart composition](../coglet-hub/trusted-local-restart.md)
uses this same in-process basis for actual changed-Wasm successor dispatch and
native execution; it adds no cross-process basis transport or production build authority.

## Installed manifest admission (trusted-local observation only)

`DeviceHandler::admit_installed_patch` consumes an `InstalledPatchBasis` and a
complete candidate code map. Its non-deserializable `InstalledManifestAdmission`
records the exact basis/candidate after reusing the receiver's real manifest and
ABI admission, actual effective guest operation/resource grants, catalog and
contract profile within the final authenticated SQL/coordinator/WAL observation.
It does not infer guest grants from the manage.patch reader grant generation.
The input is bounded before copying/hashing, and the blocking task shares the
existing bounded reader capacity even if its async waiter is cancelled.

The original observation must match every identity, reader/ticket, applied
provenance, generation/floor and file byte. Receiver lifetime is also bound by a
weak owner reference: an equal-history replacement handler cannot accept an old
basis, and the witness does not retain a handler, service or WAL. The immutable
receiver configuration supplies grant/catalog/profile identity; replacing it
requires revoking the embedding's original Optimizer epoch, not retaining an
obsolete handler as authority.

`InstalledPatchBasis::original_receiver_retired` is a read-only diagnostic: true
means the ORIGINAL handler has no strong owners and its weak recovery tasks cannot
resurrect it. It does not retire independent service, transport or WAL owners.
The embedding must drain them and verify exclusive custody separately before
launching another receiver. False grants no lease or new-effect permission.

`matches_observation` compares authenticated snapshots only, NOT current grant
or base validity. `revalidate_installed_patch` performs a fresh observation for a
NEW effect and refuses pending custody or any changed basis (including ABA).
An embedding sharing the ORIGINAL witness in an `Arc` can instead await
`InstalledManifestAdmission::check_current_for_new_effect(&arc)`. This borrowed
check reuses that witness's private weak receiver identity and exact candidate;
no handler parameter, replacement snapshot or authority is accepted or returned.
It reauthenticates original history, reader/delegation and effective guest
manifest/ABI within fresh receiver cuts. It does not clone candidate bytes to
queue the bounded worker, and cancellation does not free its permit or active
receiver custody before the worker actually exits. Between calls an `Arc` owns
only immutable evidence, not a handler, service or WAL.

Fresh checks MUST run outside Store writers, Kernel locks and receiver/service
locks. Never place them in generic compatibility or signing-retention callbacks
that already hold a Store writer. Success is still not a lease: retain original
authority/epoch/clock/deadline checks and the final receiver base/generation CAS.
Neither fresh-check API is an original-operation receipt recovery API; use the
existing receipt reconciliation path for queued/applied effects. The shared
check never mutates/refreshes an observation, including after a refusal.

This API alone is not semantic state compatibility, build/R3 qualification,
promotion permission or six-gate M3 acceptance. The Optimizer now separately
enforces a protected explicit private-state decision over the exact build scope;
that assertion is not inferred from native replay or from this receiver witness.
The Router's trusted-local Optimizer host binds this witness into the ORIGINAL
installed qualification/authority, installed reservation, NEW-effect dispatch and
Kernel-selected restore. That composition is not implemented by this runtime API
alone. Its native freeze qualification remains separate; existing exact
reviewed-code comparisons must not be relabelled semantic guest-state proof.
The installed_manifest tests use real signed receiver operations but do not run
native sandbox evaluation or qualify Mac execution.

## Fixed gateway-origin prerequisite (trusted local opt-in)

`device::TargetPin.gateway_origin` optionally freezes one ABI 1.0 origin under
an exact trusted-local surface-0.1 or surface-0.2 name-validation profile.
`GatewayOriginPin.contract_profile` defaults to surface-0.1 when omitted; default
serialization remains unchanged for existing WAL and gateway policy pins.
Surface-0.2 must be explicitly pinned and cannot adopt or rebind a surface-0.1
policy. The same pinned profile selects the gateway's committed-record validator.
`TargetPin.contract_profile` independently pins installed admission (omission is
surface-0.1; null and unknown profiles are refused). A configured gateway origin
must use exactly that profile before recovery can start. Locally constructed
surface-0.2 setups retain the profile through signed artifact history and every
code successor; surface-0.1 keeps its historical omitted-field shape. Recovered
WALs are checked, never relabeled, before service publication or installation.
Profile-aware manifest admission still requires catalog membership, operation
grants and resource leases and refuses ABI 1.1 without Database authority.
These are installed admission/recovery prerequisites, not native execution or
private memory/provider disclosure qualification; private transport and provider
fences remain unchanged. `GatewayOriginPin` binds the target and trace, decoded executable SHA-256,
deterministic-CBOR manifest SHA-256, and the Git tree hash of the **complete**
`/code/` projection. `GatewayOriginPin::from_setup` derives these pins from trusted
setup; it is not remote attestation. `RuntimeService::open_with_gateway_origin`
and device install/open validate the actual recovered and staged runtime before
normalization, install or migration commits and before service-map publication.
Device targets additionally require native-engine support and a matching native
schedule. Existing completed segments and legacy ABI states are ineligible.

The optional policy is retained in the local WAL and compared on reopen: an
opted-in WAL cannot be reopened without the same policy, including through the
ordinary unrestricted constructor. Old WAL state omitting the field remains
compatible. A previously unrestricted, otherwise eligible origin may adopt a
policy; after adoption there is no disable/rebind setter. WAL/config ownership
and rollback protection remain operator responsibilities; deleting/replacing a
WAL is not runtime attestation or an authorized migration mechanism.

The coordinator fences first attempt and seal traces, attempt reconciliation,
native enable, every segment/code/hash successor, and new installed patch
admission. Exact prior operation receipts remain reconcilable. Database recovery
retains the coordinator policy and revalidates before publishing reloaded state.
A same-origin trailing seal is allowed, but **cannot be followed by a new
segment**: export-induced sealing can therefore permanently stop this target's
execution. This safety/availability tradeoff is intentional in the narrow mode.

This is a prerequisite only, **not a configured or qualified shipping gateway
host**. Authenticated daemon adoption/readiness, record paging/binding/cursor
custody, provider authorization, worker lifetime and retention remain separate
host obligations. No RPC, frozen schema, historical step lookup or provider
adapter is changed by this policy.

The opt-in `gateway_origin_daemon` controls
`configured_host::configured_host_native_success_restart_exact_inbox` and
`configured_host::configured_host_surface02_native_success_restart_exact_inbox`
require an explicitly built `COGLET_GATEWAY_HOST_BIN` and `--ignored` selection.
They compose the actual `coglet-hub serve` and `cogletd --router-service`
subprocesses with a synthetic WAT guest and loopback provider. The Surface02
control pins both installed target and origin profiles, negotiates 0.2 through
`DeviceConfig.adapter` before and after process restart, and checks exact durable
inbox confirmation with one provider call. Fresh fixture socket paths preserve
stale socket entries instead of pretending the daemon recovers them. This is
public synthetic listener/gateway composition, not compiled product, app
operation, private disclosure, whole-suite, or deployed service qualification.
## Experimental private ownership foundation

`private-ownership-foundation` is default-off and is NOT H-private
qualification or a safe product mode. It provides local configuration, WAL
custody and publication-fence primitives. Speech event admission, queued leases,
heard barriers and unentered heard boundary changes now retain and recheck local
ownership provenance independently of adapter grant epochs. Preparation retires
both participants' pending private observations; entered attempts and historical
journals remain unchanged. Mixed-source unentered heard changes are retired as a
whole, never rewritten by guessed payload filtering.

The existing authenticated `manage.read` receiver now classifies heard files and
step records from retained source/owner/epoch provenance. Step dependencies are
cumulative because every journal includes full file snapshots: a later timer turn
cannot declassify an earlier private archive. Legacy/unknown/mixed provenance and
missing step IDs are refused uniformly. Unknown guest-derived file/log exports
from private-bearing targets are refused as a whole, even to a current owner.
`private_read_receiver_authenticated_owner_slice` exercises a real encrypted iroh
owner-positive step read, unbound/revoked/wrong-ticket/wrong-target/foreign-actor
correlation negatives, WAL reopen and an actual prepared-owner read refusal.
`receiver_read_classifies_private_artifacts_from_retained_provenance_only` covers
later non-speech snapshot dependencies, legacy history, stale epochs and tampered
heard bytes. The binary heard archive itself is still not a UTF-8 read positive.

Successful unary `manage.read` and terminal `manage.step` replies go through the transport's
handler-owned `ReplyPublication` hook (default `None` = unchanged ordinary write).
Before EVERY write poll, a blocking worker re-runs fresh Authority, path limits
and the WAL owner/epoch/revision stamps captured for that exact local invocation;
it holds the Authority writer transaction, WAL state lock and short per-target
fence through the actual synchronous poll, releasing all on Pending. Prepare and
actor unbind cancel registered streams (reset, code 1) and wait for them before
acknowledging; even a cancelled blocking worker retains stream/registration custody
until reset. Concurrent identical requests cannot exchange revision captures.
`private_publication_tests` cover real iroh owner reads, held replies, revoke+rebind,
reset-before-ack, and actual flow-control Pending with pre-connection 1024-byte
windows plus code-1 reset while the peer is not reading. Separate callback tests
check the cross-connection Authority writer fence and invocation isolation.
Independent Authority changes are also rechecked off-reactor while a reply is
flow-control blocked or waiting for FIN acknowledgment. The target interval is
250 ms, with at most four concurrent revalidators process-wide and one per stream.
A two-second freshness deadline fails closed on permit/worker contention. Refusal
is sticky across monitor-future cancellation and detached workers, including
panics; late success cannot resurrect a refused stream. Tests exercise independent
peer/grant/delegation/ticket revocation, combined expiry and clock loss in both
transport states, with code-1 resets and no additional write poll. Authorized
controls decode the complete frame and compare its full result. FIN tests use a
loopback UDP forwarder dropping acknowledgment traffic; flow-control tests keep
both pre-connection windows at 1024 bytes. Custody/timeout tests are components,
not additional wire or acceptance qualification.

This is periodic detection, NOT atomic independent revoke-and-drain: timers are
scheduler-driven, external revoke does not wait for a reset, and bytes already
received cannot be recalled. Local prepare/unbind remain the explicit synchronous
drain boundary. Terminal step results retain their exact committed journal digest
and cumulative provenance with the original operation in the same WAL commit.
Missing/tainted legacy custody, failed/cancelled operations and ambiguous numeric
step IDs after a signed code cut refuse export rather than borrowing newer
provenance. Unknown and inaccessible private `hub.receipt` IDs and private-bearing
`hub.status` replies are conservatively refused; these are not owner positives.
Real iroh terminal-step tests currently retrieve a locally seeded, genuinely
committed operation; fresh wire admission through guest execution is not proven.
Remaining gaps include owner-positive streaming/tail/status/receipt/error surfaces,
stronger independent-revoke cancellation qualification, reconnect/restart transport
races, action/provider paths and archive/sealing consumers. No test above qualifies
all seven ADR-0038 acceptance cases. H-private is NOT qualified.
Do not enable it in a product.

The ADR-0038 local sequence is initial owner/observer provisioning, then explicit
`DeviceHandler::pin_private_transfer` on each participant, followed by prepare,
router commit and runtime commit. The local pin retains the exact signed intent
(including both targets/runtimes, source, generations and epochs) in the existing
WAL. A router signature by itself does not provision that approval. No operation
installs an actor grant, peer grant or adapter lease as a side effect of transfer.

Completed signed artifacts are retained for lookup-only historical retries;
replaying one cannot clear a higher pending fence or lower the live epoch.
Private publication permits are process-instance and revocation-revision bound:
restarting, or revoking/rebinding the same actor, cannot resurrect an old permit.
These are component guarantees, not authenticated stream-disclosure proof.

## Verification

See [daemon-restart.md](daemon-restart.md) for ADR-0027 boot revalidation,
real guest-after-SIGKILL proof, the named requirement matrix, CPU-loaded stress
method and the explicit supervisor socket-cleanup / queued-pause boundaries.

See [native-engine.md](native-engine.md) for the opt-in real-Wasm scheduler,
trusted supervisor configuration and its remaining qualification limits.
Apple evidence is [run 45286035005](https://github.com/softmax-universe/coglet/actions/runs/45286035005),
source head `a73a322472c11478857a81c2aa1ab42b8b7c6d3e`: native arm64 macOS
engine/runtime default + native-engine suites and compiled echo C-ABI smoke
passed with zero ignored tests. x86_64 macOS was cross-built; arm64 iOS was
archive-built and SDK-linked (minimum 15.0), **not executed on a device**.
The evidence table distinguishes this snapshot from final PR-head checks.

```sh
cargo test -p coglet-runtime
cargo clippy -p coglet-runtime --all-targets -- -D warnings
cargo fmt -p coglet-runtime -- --check
python3 crates/coglet-runtime/tools/check-primary-abi.py
python3 crates/coglet-runtime/tools/check-surface.py
```

The launcher runs the unmodified `conformance/abi/cases.json` corpus through the
official black-box harness and actual `cogletd --mock-stdio` executable: all 21
primary cases pass, with no skipped cases. It checks the fresh JUnit case names
and counts; this is a **subset gate, not full ABI conformance**. The executable
does not read case data or expected responses; it computes records through the
runtime and mock engine. Each step emits the full result and then a hash-only
frame because the harness's separate `journal_hash` assertion consumes a frame.

Rust integration tests also compare complete journals and hashes. The replay
test supplies the same independent mock program twice, drives
it with recorded inputs, compares every step, and checks that a changed program
fails. No recorded output files or return values are fed into guest execution.

## Baseline milestone and follow-up boundaries

The primary ABI baseline does not qualify full ABI. Operational Linux surface
qualification is documented separately in [qualification.md](qualification.md),
with exact native test names, ownership and supported bounds. The small frozen
negotiation corpus alone is not operational evidence. See also the
[ready-output C ABI qualification matrix](READY_OUTPUT_QUALIFICATION.md) for
ADR-0034's post-tick ordering guarantee, actual Swift SDK counterexample/control,
bounded timing and explicit non-real-time/platform limits.
`every_primary_abi_case_is_executed` also independently replays
all 21 primary cases and compares every per-step state hash.

Remaining qualification is owned serially by board cards:
- `t_01a2085c6e546405`: operational surface, production daemon and durable outbox
  (implemented; independent review/CI/landing recorded on PR #53).
- `t_01a2085cca051179`: full ABI profiles, engine recovery and trace import/export.

The unimplemented boundaries remain explicit:

- All frozen ABI wire profile adapters are exercised by
  `python3 crates/coglet-runtime/tools/check-abi.py`: 128 cases, zero failures/skips.
  This is aggregate profile coverage, not one engine executing every program:
  runtime scripted steps and archive checks, actual WAMR module admission, and
  the SDK/shared native mock reference-guest route. The launcher builds the
  `native-engine` feature; feature-free binaries refuse module admission. The
  admission-only fixture mode explicitly maps `fixture.interpreter` to the pinned
  WAMR interpreter; unsupported modes fail before instantiation. Manifest admission
  uses the supplied trusted catalog and authorization snapshot, not transport
  authentication or live lease freshness. Archive view selection is an explicit
  process argument (`--trace-view state|validity`), never a case-name lookup.
  Heard archive fixture setup is entirely supplied in each trace; registry labels
  require no live provider. Recursive inventory and fresh JUnit checks fail closed
  on new/unrouted files, failures or skips. All-profile independent replay remains
  a separate gate; offline archive reconstruction does not satisfy it.
- Native orchestration now attaches the durable service explicitly in both transports.
  The default probe modes remain negotiation-only. Linux native clock continuity uses
  BOOTTIME (including suspension/downtime), not per-link elapsed time or wall-clock
  guesses. A changed boot identity, old unanchored dispatch ledger or poisoned WAL
  fails closed. macOS uses `kern.bootsessionuuid`; iOS uses a race-safe OS-entropy
  process epoch ([ADR-0039](../../docs/adr/0039-ios-process-runtime-clock.md)).
  Both use checked `mach_continuous_time`. iOS anchored WALs refuse cross-process
  reopen before engine admission; same-process reopen retains elapsed time.
  Entropy/clock failure has no fallback. This is not physical-device qualification.
  See [Apple evidence](native-engine.md#apple-platform-evidence) for execution vs link scope.
  Dispatch order is retained/checked against initial intent order and committed action
  arrays, not sorted IDs. Expired undispatched intents receive durable local rejections.
- Operational private events and reads use the shared library session attached
  by both service-backed native endpoints. Private event admission intersects
  manifest subscriptions with current grants/resources; grant replacement, expiry,
  disconnect and restart purge old-lease queued input while retaining sequence
  highwaters. Capture identities are never reopened across epochs/reconnects;
  partial/end revisions must increase, and late/equal revisions are counted without
  forwarding private text or queueing a wake. Source highwater, revision/end fence
  and enqueue are one WAL transaction. Provider tool calls require a retained
  successful owner session and identical repeated calls do not queue another event.
  Tombstones are non-evicting and capped at 4096 utterances plus 4096 provider calls
  per service; exhaustion fails closed, requiring explicit supervisor lifecycle
  reconciliation, not silent eviction/reuse. This is a bounded qualification route,
  not an indefinitely running speech service.
  Native reads never invent guest events; pending+completed observations are bounded
  to 128 with 4096 non-evicting correlation tombstones per connection. Stale durable
  epochs purge read replies/results. Heard reads require a retained accepted speaker
  item and current speaker lease; provider-native items bind conservatively to an
  unambiguous retained live session (see live-heard.md for lifecycle restrictions).
  Both native transports initiate heard reads from authenticated
  position/barge observations when speech.history is advertised. An atomic durable
  barrier prevents reasoning until the corresponding runtime.heard boundary is
  committed; revoke, expiry, disconnect and restart purge abandoned barriers with
  private input. This is a runtime policy, not a new guest import or surface RPC.
- Close/disconnect with real device I/O and complete speech temporal normalization
  remain unqualified. The native operational test backend is a deterministic receipt
  ledger, not a physical device/provider or production surface SDK qualification.
- Opt-in native scheduling is operational over socket and C ABI, with real Wasm
  tests for commit-before-dispatch call order, trap rollback, one-time batch
  consumption and byte-identical reconciliation after WAL reopen. The default
  feature-free service mode only hosts the outbox. Native execution currently
  refuses all WASI imports; full transactional WASI is the serial ABI qualification
  gate. No arguments still prints the version and exits.
- Trace headers/blob import/export and offline archive validation now cover all
  frozen boundary/receipt, provenance and heard-archive vectors in the Rust target
  `complete_frozen_archive_profiles_validate_without_guest_execution`. Import
  reconstructs host calls/pending state, checks mount-constrained recorded guest
  deltas and recomputes hashes. It is **not** independent guest re-execution,
  signature verification or proof of a producer's cutoff/completeness. Use
  `Runtime::replay` with an independently supplied program for re-execution.
  `RuntimeService::export_trace` includes reopened journal history and seals any
  staged applied boundary durably before export; imports retain all verified blobs.
  `RuntimeService::start_segment` now atomically transfers the complete coordinator
  state in the same exclusively locked WAL. Retained segment cutoffs and immutable
  headers bind predecessor seals to successor host state; old journals and dispatch
  receipts are never cleared. `export_segment` retains sealed predecessor exports.
  `durable_segment_transfer_retains_history_router_and_trace_local_chain` exercises
  three segments, reopen, trace-local counters, pending timer delivery, old exports,
  and forged headers/cutoffs/clock/source-floor rejection. Native scheduling must be
  re-enabled explicitly with the successor trace identity.
- Admission and attempt errors are distinct. `Engine::admit` cannot run guest code;
  native load/instantiate happens there, with one unchanged deadline through entry.
  Known guest failures return observed usage and produce ordinary aborted records.
  Before execute, the coordinator durably reserves the exact inputs. Unknown engine
  errors, malformed reports and uncertain commits retain a non-retryable fence across
  reopen. No unknown usage is fabricated. `recover_attempt` accepts a complete,
  caller-authenticated original worker observation, validates its exact inputs and
  host transitions, and atomically commits it without guest execution. It is not
  authentication or independent guest replay. If no observation survives (including
  a crash between durable reservation and guest entry), the guest remains fenced;
  there is deliberately no unsafe "clear and retry" API. Exports/seals/segmentation
  refuse unresolved attempts. Later terminal appends backpressure until recovery.
  Private leases are revoked on restart, but the already-attempted queue prefix is
  retained solely for reconciliation, never fresh guest delivery.
- Recovery reconstructs files, lifetime IDs, pending effects and inbox wakes from
  the configured immutable root and each segment's recorded host transitions.
  Router checks include capacity, reserved ordinal order, schemas, exact pending
  inbox-wake completeness, timer bindings and source reservation uniqueness. Fresh
  services atomically seed all initial inbox wakes. Private leases bind ordinal,
  exact event, source, epoch, nonzero expiry and source highwaters before cleanup.
  Recovery verifies retained blob digests and reruns no-guest attempt preflight on
  a disposable clone, including effective budgets, event/boundary semantics and
  engine/grants/seed shapes. Own-source reservations are derived from the whole
  multi-segment WAL, router and host-appended inbox: duplicate reuse and generated
  wake gaps fail closed; authenticated boundary inputs may advance their source
  floor. Clock continuity retains cross-segment lower-bound checks. Header-less old WALs fail
  closed; there is no silent migration. The WAL has a 64 MiB state-frame bound and
  no reclamation yet; segment headers/history consume storage and can eventually
  backpressure, rather than evict lifetime data or receipts.
- `seal_boundary` atomically persists the seal, inbox append/pending removal and
  newly queued inbox wakes; heard-only seals queue no wake. Applied staged changes
  enter the next real step or a trailing seal, including zero-step exports.
- Native pump liveness while fenced retains existing IDs but refuses new dispatches
  and terminal appends. Typed GuestExit (including zero) maps to guest_return;
  native WASI is still refused, so this is not a proc_exit execution proof.
  See [ABI applicability and remaining gates](abi-qualification.md). Real WAMR
  two-step journal replay now compares state hashes with independent execution:
  wall duration observations may differ, but both observed limits/status and all
  deterministic record fields remain checked. Simple enqueue retains bounded
  tail admission while fenced; it cannot consume or reorder the attempted prefix.
- Independent exact-head review, green CI, merge, and board review handoff.
  Segment transfer also retains pending actions, LLM requests, inbox wakes and
  durable dispatch receipts across successor reopen. Extra malformed
  header/record/blob and divergent-program replay refusals are named tests.

The internal WAL format is not the exported ABI journal. Each internal commit
contains runtime host state and an optional ABI record in one checked frame;
`DurableStore::export_journal` emits only u32be-framed deterministic CBOR ABI
records. Complete corrupt frames fail closed; only incomplete trailing bytes are
truncated. Silently rolling back a complete corrupt commit could re-dispatch an
already executed external effect and is not an acceptable recovery strategy.

The supervisor must supply a private persistent directory for WAL storage.
Public coordinator event admission assumes prior surface authorization; reserved
runtime/inbox events are refused at that external seam.

`Runtime::from_fixture` is test setup, not a production archive admission API.
The primary `abi.step` setup has no `initial_actions` field and therefore defaults
it to empty; future trace import must require the complete header explicitly.
The shared source sequence persists in service state and advances for committed
runtime-source events and receipt appends. Fresh fixture setup starts at zero;
production restart/segment transfer must retain the full lifetime source metadata.

## Native surface boundary

`tests/operational_surface.rs` separately exercises the library authority and WAL
seams (not native operational qualification). Named tests cover byte-identical
retry after clock advance, reconnect recovery without a new action, authenticated
source/admission binding, one terminal append across restart, zero-step trailing
export, persistent grant-epoch fencing and deadline-relative retention. Native
transport evidence and the distinction between runtime pending work and actual
device-I/O shutdown are explicit in [qualification.md](qualification.md).

`tests/native_operational.rs` exercises the actual C pointer boundary and an actual
`cogletd` Unix-socket subprocess. Both paths check reverse-lexical invocation order,
byte-identical automatic retries after clock advance and WAL reopen without fresh
grants, accepted-action health counts, authenticated outcomes and duplicate terminal
delivery, and kill. Reopened WALs contain exactly one terminal mutation/wake per
action. Separate regressions inject a real OS WAL-write failure and check clock and
retained-dispatch fencing, and reject an expired outbox head without starving later
actions. Two further actual native-path tests send start/partial/end and stale
revisions, read back durable end fences/discard counts, and prove disconnected
private input is not revived. Library tests prove source-order guest delivery and
that router-full does not commit a revision/highwater. Playback tests additionally
cover item/stream owner/epoch/chunk bindings, exact barge pairing, terminal freeze,
provider-native item ownership and durable recovery (see live-heard.md for the
conservative provider lifecycle restrictions). Heard regressions cover
native socket/C reads, conservative prefix construction, revoked late replies and
runtime-clock barrier expiry. With native-engine, those same native paths execute
real Wasm and verify runtime.heard precedes each position-consuming step.

`cargo build -p coglet-runtime --lib` produces static and shared libraries.
`include/coglet_runtime.h` exposes the frozen coglet_surface_open/send/recv/close
signatures plus runtime-owned configure/start/stop. Before open,
trusted application code configures UTF-8 JSON with `surface` and
`permitted_coglets`. Configuration is immutable per process, identical retries
are idempotent, and hello supplies no authentication. Handle calls must be
serialized and recv polled at least once per second on the non-audio control
queue. No calls after close. Unsupported operations cannot acquire authority.

To attach the durable service, call `coglet_runtime_start` with UTF-8 JSON
`{"wal":"/absolute/private/state.wal","setup":{...}}` before opening links.
`setup` is the current runtime configuration shape (code/manifest/files/pending
ledgers); this is not yet a production signed archive admission API. Stop returns
would-block while any service-backed link remains live; close links before restart.
Without start, open remains the existing negotiation probe. Linux and Apple clocks
support supervised start; [Apple evidence](native-engine.md#apple-platform-evidence)
distinguishes native macOS execution from iOS archive/link only. Startup JSON has a
separate 16 MiB bound because it carries hex-encoded Wasm; surface frame limits do
not change. The supervisor remains trusted and signed archive admission is open.

The equivalent Linux daemon transport is:
`cogletd --surface-service-socket SOCKET BINDING_JSON PEER_UID WAL SETUP_JSON`.
This mode serves the coordinator and optionally the qualified native-engine scheduler
described above. Supply a supervisor-owned persistent WAL directory.

On Linux, `cogletd --surface-probe-socket ABSOLUTE_PATH BINDING_JSON PEER_UID`
serves the same negotiation shell. The parent directory must be owned mode0700
(or is created mode0700), the socket is0600, and SO_PEERCRED must match the
supervisor-configured peer UID. Ancestors must be supervisor-trusted; existing
socket paths are never unlinked. This mode is NOT the production runtime daemon.

`check-surface.py` stages unchanged original surface cases whose peer_role is
surface (the harness plays a surface, runtime is under test). **All current
runtime-side cases are negotiation-only**: two cases over each real transport,
four passes with zero skips. It verifies the fresh JUnit inventory, and compiles
and runs `tests/native_surface.c` against the actual shared library. Native probes
cover null/unsupported open, copied input lifetime, size query, short-buffer
nondequeue, exact read, would-block/n=0, bounded-send no-effect, malformed input,
close, unsolicited heartbeat and stale-link timeout. Rust tests cover hostile
binding/lifecycle/profile, framing, UID denial, path permissions and idle socket
heartbeats. These tests alone do not qualify grant/private-event/dispatch
semantics; the separate operational/native targets supply that evidence.
