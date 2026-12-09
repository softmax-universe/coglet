# Calibrated ordinary Work ingress

This is durable native admission, not installed executor qualification or permission
to run the admitted guest. No production rollout is supported by this slice.

## Required invariants

- Preserve the exact original nine-field request body and common correlation.
  Only the separately retained `ExecutionDeadline.local_deadline` is executor time.
- Admit each request at most once. Retain its original mapping, body and source
  epoch forever within the bounded ledger; never renew, evict, reinterpret or
  readopt an uncertain request, including after reopen.
- Calibration must come from the actual original runtime over the actual current
  encrypted peer connection, bracketed by the actual executor native epoch.
  A serialized projection or WorkLink offset cannot create live evidence.
- Hold current request-specific Store/Authority/peering policy before receiver WAL
  custody. Recheck trusted native and Authority time immediately before the write.
- Queue, source highwater, admission metadata and append-only request projection
  must be one receiver WAL state transition. No partial receiver admission on a
  precommit refusal. SQL and receiver WAL are separate durability domains.
- Restart preserves all historical bindings but restores no live evidence.
  Request B must not borrow A's calibration; expired A does not prevent admission
  of a genuinely new B. Previously delivered legacy A cannot gain calibration.

## Current mechanism

`Store::work_executor_admit` takes the existing receiver service, its negotiated
SurfaceSession, the actual PeeringSession, exact assignment and opaque evidence.
It checks the service association and acquires the existing Store IMMEDIATE writer
before the coordinator. The first transaction durably burns assigned/attempted;
any later failure remains possibly entered/unknown and is not retryable. A second
writer rechecks the unchanged WorkLink, consumer Witness, route and original
body/correlation. It uses the existing SQL-free Authority window for the final
receiver callback; there is no fallible SQL commit after receiver publication.

`RuntimeService::admit_calibrated_work` joins ordinary authenticated surface
admission with an immutable bounded request record and exactly one
`runtime.work_clock` append at `/data/runtime/work-clock.json`. It refuses overlap
with an unresolved attempt, pending LLM request or pending action. The callback
performs no guest execution. Live request registrations retain only opaque
calibration evidence, the actual peer and the original Surface connection's
lock-free transport binding, not a RuntimeClockSource/Arc cycle. Drop/disconnect
retire that exact connection even if a new connection reuses its source/epoch.
Kill/purge also durably fence matching admissions and evict their live evidence;
original admission, projection and ID reservations remain immutable. Ordinary
Surface and hub-inbox ingress refuse any already-admitted request ID, including
mutated bodies. Legacy-delivery detection inspects the currently staged inbox,
not merely the preceding committed guest snapshot.
`check_calibrated_work` reads the independently retained exact request row before
checking current native evidence and original connection custody. It is an
observation, not an effect permit.

## Explicit remaining boundary

A runtime containing calibrated admissions refuses ordinary guest execution at
the shared synchronous/detached preparation boundary. Do not enable a listener or
roll this out as a working executor until request-specific native entry, timer,
pending expiry, returned-transaction, asynchronous LLM, provider and final-writer
joins are implemented together. The existing exact-target RuntimeEntryAuthority
is reusable but is not by itself request-specific WorkLink authority.

The full engineering owner card remains open. No installed Mac app, signed helper,
provider, original runtime epoch, original history or release tag is changed here.
Coordinate the eventual hosted rollout with the Part2 and A2 custody owners.

## Named executable checks

- `work_admission_atomic_successors_do_not_renew_expired_original_and_restart_refuses`
- `work_admission_precommit_current_peer_mapping_expiry_and_authority_faults_are_atomic`
- `work_admission_refuses_previously_staged_inbox_without_wal_or_projection_change`
- `work_admission_refuses_uncalibrated_surface_and_inbox_duplicates_by_request`
- `work_admission_original_surface_connection_kill_disconnect_drop_and_purge_fence`
- `installed_service_real_native_work_admission_both_clock_signs_and_refuses_reopen`

The runtime checks use injected native-clock faults and MockEngine original
emission with real encrypted peering. The final hub check executes actual WAMR
origin emission with
nonzero measured compute and the production encrypted Service calibration, then
joins actual Store admission and receiver WAL retention in both unequal-clock
signs. Its initial receiver route staging uses fixture transport flags, not proof
of encrypted receiver-route admission. Anonymous app relay is simulated; no
installed Mac/helper/provider/private-memory success is claimed.
