# ABI 1.2 staged adapter read extension

This additive extension does not change the default ABI in [abi.md](abi.md),
the DB extension, or any frozen product capability catalog. Its request codec,
SDK and explicit engine import policy are implemented. **The production runtime
profile is not enabled:** durable source preparation, journal/archive transitions,
dispatch and terminal publication must be implemented together before manifest
admission may select it. Engine import admission is not runtime authorization.

## Import and request

Only an explicitly selected `guest-read-1.2` execution profile may admit
`coglet_v0.read(ptr: i32, len: i32) -> i32`. It has the same unsigned pointer,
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

Production service and daemon admission for ABI 1.2 remains disabled. The
native test fixture exercises the private read path, including a subsequent
guest request contingent on the exact terminal inbox bytes.

The remaining integration is indivisible for production admission:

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

Production qualification requires the actual daemon running the profile through
restart, revoke, owner and schema cuts as well as independent offline replay.
The production daemon's refusal test and native fixture results do not satisfy
the daemon execution requirement. Product camera reads
remain bounded answer/availability only (no frames, URLs or credentials); FindMy
remains a single-item answer. This extension grants no retention, shared memory,
export permission, physical action, or new catalog operation.
