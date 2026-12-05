# ABI 1.2 staged adapter read extension

This additive extension does not change the default ABI in [abi.md](abi.md),
the DB extension, or any frozen product capability catalog. Production execution
requires a `native-engine` build, manifest version `1.2` with
`execution_profile: "guest-read-1.2"`, and an explicitly configured native
schedule. For `cogletd --surface-service-socket`, supply `native_schedule` in
the trusted setup JSON. Use `runtime_bytes: 8388608` and `stack_bytes: 65536`
for the execution limits shared with offline replay. Select the Surface wire
profile and provision any extension catalog separately. Adapter operations still require the authenticated
session and its current grants.

## Import and request

Only an explicitly selected `guest-read-1.2` execution profile may admit
`coglet_v0.read(ptr: i32, len: i32) -> i32`. This profile fixes native execution
limits at `runtime_bytes = 8388608` and `stack_bytes = 65536`; other native
limit selections are refused before guest admission. Authenticated standalone
replay uses those same limits, so it cannot change stack/pool-dependent guest
outcomes. The default and database profiles keep their existing policies.
The read import has the same unsigned pointer,
copy-before-reentry, per-step budget and return-code rules as the four default
imports. Default ABI 1.0/1.1 admission denies `read`; read admission denies `db`.
Combined DB/read policy is unsupported and fails closed, including modules that
happen not to use both imports. The SDK feature is `async-read`; an existing SDK
Host that does not implement `stage_read` returns permission_denied.

The closed deterministic-CBOR request map is:

```text
{id: common.correlation-id, surface: common.surface-id,
 capability: common.capability-name, args: common.profile-map,
 deadline: common.uint64, correlation_id: common.correlation-id}
```

The common rules are imported unchanged from [common.cddl](messages/common.cddl).
Requests are at most 65,536 encoded bytes. Unknown keys and sequence-shaped
structs are invalid. There is deliberately no guest `coglet`, owner, grant epoch,
revision, source pin or resource-authorization field. The runtime derives these
from the admitted execution. Deadline is the original absolute runtime deadline,
not permission to refresh an observation after reconnect.

`0` means staged, never sampled/admitted/completed. IDs have their own lifetime
read ledger and rejected requests reserve nothing. No import performs adapter IO.

## Published structural contracts

The additive namespace is `guest_read12` in
[messages/guest_read12.cddl](messages/guest_read12.cddl) and
[messages/guest_read12.schema.json](messages/guest_read12.schema.json).
`read12-manifest`, `read12-input`, `read12-step-record`,
`read12-boundary-record` and `read12-trace` select the ordinary naming profile;
`s02-read12-manifest`, `s02-read12-input`, `s02-read12-step-record` and
`s02-read12-trace` select the unchanged Surface02 naming rules. Both use
`read12-boundary-record`. Source pins, context, pending ledger and original
attempts are closed typed structures, not caller-provided authority.
[Shared vectors](fixtures/guest_read12/cases.json) include deterministic CBOR
and malformed cases; runtime semantic checks additionally bind those structures
to the original guest, request and recorded transition.

## Private preparation and release

The runtime prepares the terminal inbox and wake as a private candidate. It
first fsyncs the validated reply under the original attempt ID in the existing
runtime WAL. A preparation changes neither the guest filesystem nor the queue.
The coordinator then encodes the terminal WAL frame in full and checks the
original authority against the current source, installed code revision and
generation, Wasm, manifest, grant, owner, operation, resources, epoch and kill
state.

The output lease's atomic state observation is the release decision point. The
coordinator holds exclusive runtime and session custody and samples the
monotonic clock after that observation to bound the original deadline and both
lease expiries at the decision point. An already authorized decision can finish
persisting after a concurrent revoke. The inbox and wake first become visible
after the authorized frame is durable. The output gate's mutex stays scoped to
the bounded nonblocking socket send. A complete release frame
consumes the attempt and its preparation atomically. A crash with only the
preparation durable recovers as sanitized `unavailable`, without private values
or another adapter observation.

## Originating native request return

The optional Rust embedding [originating native return](guest-read-return.md)
contract returns only this original single-query reply to a freshly authorized
in-process consumer. It adds no guest export, history/manager route, catalog
operation or second adapter read. Unregistered requests retain the existing
private guest-only behavior.

## Private offline archives

The ABI 1.2 trace extends the frozen header with `contract_profile`,
`initial_reads`, `final_reads`, `initial_read_attempts` and
`final_read_attempts`. All five fields are required. Replay uses the
authenticated contract profile. Each ledger contains the lifetime `ids` and a
map of `pending` requests and their original pins. The native preparation records
the required `installed_revision` pin in `read_context`, and staging copies it
verbatim into the pending request. For a managed device it is the SHA-256 of the
deterministic CBOR array `[live_code_revision, generation]`. Unmanaged fixtures
use the SHA-256 of the UTF-8 bytes `unmanaged`. A managed runtime without access
to the installed revision and generation fails closed. Replay uses the recorded
pin without accessing live installed state. Each attempt map is keyed by the
read ID and contains the exact lowercase hexadecimal native frame,
`sent_at`, `surface_at` and `wire_profile`. The mapped frame deadline is
`surface_at + (min(request.deadline, original_source_expiry) - sent_at)`,
where the original expiry is the pinned source lease expiry. Carried attempts
must match their pending requests and remain byte-identical until that request
is terminal. A segment or code-revision cut carries the predecessor's final
attempt map into the successor's initial map.

The dedicated in-process archive path requires the caller's existing
authorization to disclose the named coglet and trace. Replay requires an
independently authenticated SHA-256 of the complete deterministic-CBOR archive.
It checks the projected host transitions and final ledger, then reexecutes
the pinned guest from the archive's initial state and committed boundary
bytes. It returns replay hashes and creates no runtime WAL, live grants,
surface sessions or dispatches. The generic trace endpoints reject ABI 1.2.

## Required production qualification

Production admission requires durable preparation, dispatch, terminal publication
and replay as one execution path:

- Pin the original `ExecutionSourcePin` at preparation, including owner,
  operation, resources and surface epoch, alongside the installed code revision
  and generation and the Wasm and manifest digests. Versioned guest inputs
  must record deterministic source context so independent replay can
  recompute permission and staging returns, without inspecting live authority.
- Atomically retain successful-step reads and lifetime IDs with the journal,
  files, batch consumption and pending effects in the existing runtime WAL.
  Guest abort retains diagnostics but stages no request. No second authority DB.
- Persist the native `SurfaceSession::request_read` binding before exposure;
  recheck original/current source, installed revision and generation, grant,
  owner, operation, resources, epoch, expiry and kill state before dispatch and
  before disclosure. A cut invalidates pending authority even if it changes only
  another `/code` file or only the installed generation. Never reconstruct
  original authority from whichever source is current when dispatch resumes.
- Consume pending reads, deduplicate, append exact canonical inbox bytes and
  enqueue exactly one `runtime.inbox` wake atomically. The enclosed event kind
  is `runtime.read_reply`, using a dedicated typed `runtime.read_reply` boundary,
  not `runtime.receipt`, `hub.inbox`, or an unauthenticated event-source string.
  Generic inbox producers must not forge this boundary.
- Source cuts, revoke, expiry, owner changes and kill sanitize private negative
  results; schema-invalid replies cannot publish private values. Disconnect or
  restart after attempted exposure is terminal uncertainty, never an automatic
  resample. Retain dedup tombstones and pending causal state across archive
  segmentation/recovery. Offline replay consumes recorded boundary bytes with
  zero adapter IO and independently reexecutes the guest.

When regular native scheduling lacks authority, the daemon may deliver a
sanitized negative read wake at the head of the queue to the same installed
guest with empty grants and an empty source context. This execution carries
only the terminal wake and waits if an unrelated boundary change or another
unconsumed inbox wake could expose additional input. Timer, emit, LLM and read
imports cannot create new effects under this empty authority; local filesystem
and log operations remain available to consume and record the terminal result.
Ordinary event and positive read delivery retain their existing admission rules.

The generic `records()` and `seal_boundary(...)` APIs do not disclose ABI 1.2
private histories. Use the trace-scoped `guest_read_records(trace_id, authorize)`
or `export_guest_read_archive(trace_id, authorize)` path with the caller's
existing disclosure authorization. Generic sealing refuses this profile before
mutation. `manage.step` does not substitute a manager grant for original adapter
source admission: ABI 1.2 single-step requests terminalize as `unavailable`
before reserving execution or synthesizing a wake. Normal native scheduling
remains the supported execution entry.

Production qualification runs a compiled guest through the actual daemon and
authenticated fake adapter sockets. It covers an exact-inbox-dependent follow-up
request, SIGKILL and restart after exposure, revoke, owner and schema cuts, and
offline reexecution of the resulting private archives. Product camera reads
remain bounded to answers and availability. FindMy remains a single-item answer.
This extension grants no retention, shared memory, export permission, physical
action, or new catalog operation.
