# Local initial-deploy saga

This coordinator implements ADR-0018's local operator initial-deploy path. It
uses the existing operator socket/UID provisioning, qualified finite builder,
router Store, authenticated iroh Session and runtime durable receipt boundary.
It adds no wire methods or identifiers. Installed-target activation/hot update
is **not** qualified here.

## Startup and ownership

The protected router startup JSON accepts `recipes: [Recipe, ...]`. Each recipe
contains `target` (builder Target), `profile` (qualified Profile), `delegation`
(Delegation), `generation`, `validator` (executable path), and `quarantine`
(directory). These are existing builder types; see `src/build.rs` and the
qualified builder tests. Recipes are not authority supplied by the socket
request. The configured router identity signs; no coglet key enters the builder.
UID provisioning must separately allow the local operation and current grants
for its exact runtime, target and methods. Missing enrollment is
`unauthenticated`, missing method/target/expiry authority is `permission_denied`,
and a different installed tree is `conflict`. These are existing error codes.

`Service::with_executor` enables execution; production startup owns and joins its
background runner. Socket client deadlines only stop waiting. The durable
admitted work continues without a socket waiter. A committed enrollment makes a
Session eligible for dispatch; no unsolicited health/event request is required
from an idle runtime. Independently ordered QUIC streams can deliver a reverse
request before the runtime consumes enrollment selection. A peer's
`unauthenticated` refusal therefore leaves the operation queued, with current
local authority rechecked on the next pass and original-ID receipt reconciliation
before any mutation resend. Local missing enrollment still returns its typed
terminal error. Disconnect removes only the matching connection generation.

## Durable custody and recovery

Admission records both the canonical timeout-independent local intent and its
provisioned actor. A changed actor mapping cannot adopt historical work. The
builder retains exact signed patch bytes and provenance before any dispatch; the saga
retains its complete child envelopes before I/O. Deterministic original child
IDs are scoped by UID/local operation ID/stage. Runtime effects are not inferred
from local queued state, staging, or status.

The stages are status preflight, streaming `manage.patch`, `hub.install`,
`hub.start`, and a final running/tree/generation status observation. Only an actual applied runtime receipt permits the next mutation.
After an attempted mutation, recovery first reads `hub.receipt` with the
ORIGINAL child ID, actor, target and absent-ticket omission. Fresh receipt and
original-method authority is checked on every transport poll. Only an actual
`not_found` allows an identical original-ID resend; ambiguous/queued outcomes
remain queued. No new mutation IDs or synthetic successful runtime receipts are
created. Terminal failures/cancellation and all prior child observations remain
in the existing Store/audit. Current-authority loss fences further dispatch;
it does not pretend to undo an effect that may already have happened.

`status` retains its original observation on local-ID retry; it is not a runtime
operation receipt. `stop` uses the same durable mutation/reconciliation path.
Different intent under the same local ID conflicts. An installed different
tree is rejected before a new deploy patch rather than being replaced.

## Requirement-to-test matrix

Run on Linux (the fixture uses actual Unix peer credentials):

```
cargo test --test promotion --locked -p coglet-hub  -- operator_saga::
```

| Requirement | Named test / assertion |
| --- | --- |
| Actual socket → qualified build → streaming patch → install → start → running | `operator_real_iroh_deploy_running_stop_status` asserts actual runtime status is running |
| Lost coordinator at each deploy boundary | `operator_saga_crash_each_stage`, five barriers: post-build/pre-push (`hub.status`), post-push, post-install, post-start, and final running observation |
| Original child IDs and exact scope after recovery | crash test compares all retained envelopes, observes real receipt polling and one distinct ID per mutation |
| Immutable local retries and conflicting ID reuse | running/stop/status test compares terminal responses and rejects changed source under the same ID |
| Original-actor receipt privacy | same test has separately granted wrong-actor denial plus authorized original-actor applied control |
| Stop/status and retained observation | same test stops the real runtime and retains prior status on identical retry |
| Typed missing enrollment / missing grant / conflicting install | same test revokes enrollment/grant and tries a distinct pinned publication against an installed target |
| Admission while executor is blocked | crash test admits another actual socket request while the runtime reply is paused |
| Build does not hold global State | running test pauses the real validator and obtains a concurrent kernel status snapshot |
| Retryable peer pressure | running test injects one pre-admission busy refusal, then requires real original-ID receipt recovery and actual install success |

`coglet_mock::lifecycle::LifecyclePeer` supplies actual authenticated iroh
connections and accepts an OperationHandler; it does not generate receipt
bodies. These tests supply the production runtime DeviceHandler with its native
WAMR engine, actual durable storage, signed patches and current delegation
pins. The test wrapper pauses **after** the real handler result and discards the
coordinator before it can retain that reply. Recovery constructs a fresh
Kernel/SQLite connection and socket service against retained disk state.

These are coordinator task-abort/reopen crash simulations, not SIGKILL of a
router OS process. `operator_cogletd_deploy_running_stop_status` additionally
runs the **same** initial-deploy/retry/stop/status and typed-error exercise against
an actual native `cogletd --router-service` subprocess and the production router
connection handler, without manual session attachment. It kills and reaps that
runtime after stop, restarts it with null-invite enrollment recovery, and observes
its durable stopped state and unchanged local receipts. It does not qualify
resuming a running guest after runtime restart. Execute explicitly (this binary
acceptance and the privileged UID test are ignored in ordinary Cargo runs):

```sh
cargo build --locked -p coglet-runtime --features native-engine --bin cogletd
COGLET_TEST_COGLETD="$PWD/target/debug/cogletd" cargo test --test promotion --locked -p coglet-hub  operator_saga::operator_cogletd_deploy_running_stop_status -- --ignored --exact
cargo test --test promotion --locked -p coglet-hub  operator_peer_process::operator_peer_uid_nonowner_subprocess -- --ignored --exact
```

The real binary test first failed with a permanently queued deploy before the
enrollment/session attachment fix. The mock exercise separately injects a
non-retryable pre-handler `unauthenticated` refusal, then requires actual runtime
success (no injected successful receipts). Its conflicting-install control still
requires a terminal failure; local grant/enrollment controls still require typed
errors.

## Native M3 process handoff component proof

`managed_restart::managed_restart_native` is a separate explicit binary test. A
child test process embeds the real DeviceHandler, signed initial deploy and
installed-patch dispatch. It enables the old lease before the patch and retains
the existing same-daemon re-enable refusal. At an authenticated clear-attempt
boundary the shipped trusted-local `ManagedDaemon` owner revokes/drains and
kills/reaps that process, then launches stock native `cogletd` once against the
unchanged Authority, installed WAL, signed artifacts and router Store. Its
`recover_closed`/`enable_recovered` methods own original stop reconciliation,
fresh start and explicit new-gate enable, not test-owned lifecycle effects.
See [trusted-local restart composition](trusted-local-restart.md) for required
invariants, suggested sequencing and the dedicated single-target boundary.
It asserts new daemon/closed gate and byte-identical original applied provenance.

The old retained emergency obligation must block enable. A consumer pinned to the
new configured stop refuses an old-stop reply; the original pinned consumer
recovers that exact stop and the hub receipt. Only a fresh authorized start plus a
collision-free configured stop ID enables the new closed gate. Reused stop and
stale daemon controls refuse. The stock replacement daemon first executes the
changed generation-13 guest through authorized pause/step, with its committed
marker/hash/nonzero compute checked after exclusive WAL reopen. The original
stop and fresh start clear that pause before enable; running/enabled health then
drives real-clock durable probation to stable, retaining full-code LKG and immutable
health history. After the owner retires the stock daemon, the trusted embedding
reopens the same custody and admits AND dispatches a generation-14 successor
from the real stable generation-13 basis. Unlike admission alone, the receiver
applies its genuinely different Wasm in the original actor/ticket/method scope.
Native `manage.step` must commit that executable's guest marker with nonzero
compute; original-ID retry must not execute again. LKG remains unchanged. The
basis API is in-process only, not a new socket method, and this successor's guest
execution is distinct from daemon output-enable/probation qualification.

```sh
cargo build --locked -p coglet-transform --bins
cargo build --locked -p coglet-runtime --features native-engine --bin cogletd
COGLET_TEST_COGLETD="$PWD/target/debug/cogletd" cargo test --test promotion --locked -p coglet-hub  operator_saga::managed_restart::managed_restart_native -- --ignored --exact --nocapture
COGLET_TEST_COGLETD="$PWD/target/debug/cogletd" cargo test --test promotion --locked -p coglet-hub  operator_saga::managed_restart::managed_restart_missed_health_native -- --ignored --exact --nocapture
```

Required invariant: the pinned 1000ms window, 10ms observation interval and 100ms
exclusive health timeout remain unchanged. Healthy qualification requires an
uninterrupted window of authenticated enabled observations and genuine stable/LKG
retention; a late fresh sample cannot rescue an already expired deadline. The
negative control deliberately withholds supervisor observations for 100ms (not
producer heartbeat loss), then checks retained healthy evidence, expired reducer
state, durable reserved revoke, unchanged applied code, no stable/LKG, and exact
original configured stop reconciliation. Containment is not automatic code restore.

Suggested mechanism: the healthy test uses one awaited check at a time on a 10ms
monotonic cadence with missed ticks skipped, rather than completion-relative
sleep or overlapping catch-up checks. In-memory wait/check timings and retained
history are printed only after probation terminates; every successful retained
observation must have gap and producer age below 100ms across the full window.
Failure reporting preserves the original decision/error even if diagnostic
collection fails. A diagnostic pass cannot explain a historical refusal whose
reason was not retained, and must not be substituted for final-source qualification.

The protected Rust core job explicitly executes both selectors and checks one pass,
zero failures/ignores for each; ordinary Cargo runs ignore them and their private subprocess
helper. Legacy selected source without this test is reported NOT EXECUTED/QUALIFIED.
The process owner is shipped host-library orchestration for a trusted-local
Optimizer embedding, not a router control loop or general OS service manager.
Gate/build authorization remains fixture-only. The restarted daemon executes
changed generation-13 Wasm before probation, and the reopened trusted-local
embedding separately activates/executes a changed generation-14 successor.
Probation observes health between these explicit guest turns, not continuous
workload or physical-output liveness. Physical outputs, production
Optimizer/build authority, installed R3, automatic LKG restore and the six ADR0019
acceptance gates remain open. No output gate is reset/rearmed and no policy
freeze/tag is authorized.

## ADR-0018 security matrix

The ADR's requirement names map to these executable cases, rather than aliases
that conceal which assertion runs:

| ADR requirement | Executable case |
| --- | --- |
| `operator_peer_uid` | `operator_peer_uid_nonowner_subprocess`: actual root peer rejected before audit, service-UID positive control |
| `operator_socket_permissions` | `operator_socket_permissions`: private socket and real OS peer credentials |
| `operator_fail_closed_creds` | `operator::socket::tests::operator_fail_closed_creds`: unavailable credentials and foreign/root UID decisions; actual acquisition/rejection exercised above |
| `operator_frame_limits` | `operator_frame_limits`, `operator_socket_frame_bounds`, and bounded server tests |
| `operator_idempotency_conflict` | `operator_idempotency_conflict` and both lifecycle backend exercises |
| `operator_status_snapshot_retry` | `operator_status_snapshot_retry` and lifecycle status-after-stop immutable retry |
| `operator_saga_crash_each_stage` | same-named test: five coordinator abort/reopen barriers, original child IDs and actual receipt polls |
| `operator_receipt_audit_atomicity` | same-named test plus `operator_grant_receipt_audit_and_authority_share_one_commit` and production socket rollback controls |
| `operator_revocation_before_dispatch` | `operator_socket_revocation_resets_blocked_real_iroh_write` plus lifecycle grant-revoke denial |
| `operator_invite_hash_only` | `operator_invite_hash_only_restart_and_window_retry_stay_closed`, known-token TTL/close controls and production socket audit rollback |
| `operator_no_remote_listener` | same-named real-iroh test: all eight local operations sent raw after enrollment reset with code 1, no audit change, local socket positive control |

No physical device, iOS execution, hot update, or live deployment is claimed. The
unchanged router event conformance runner qualifies only its ten named event
cases, not the full protocol or all runtime behavior.
