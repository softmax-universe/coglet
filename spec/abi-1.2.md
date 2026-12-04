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

## Required runtime activation boundary (not implemented)

Runtime preparation is being developed on a non-production branch. It records
original read context, transactional pending reads, exact attempted envelopes,
and typed private replies, with native test fixtures. This is not a supported
production execution profile. In particular, publication still lacks a
revocation-linearized release after WAL candidate encoding, and standalone
archive transfer does not yet carry attempted-exposure uncertainty. The public
runtime service and daemon continue to refuse ABI 1.2; private test entry points
are not product APIs or permission to unblock a dependent product.

The remaining integration is indivisible for production admission:

- Pin the ORIGINAL `ExecutionSourcePin` at preparation, including owner,
  operation, resources, code/manifest revision and surface epoch. Versioned guest
  inputs must record deterministic source context so independent replay can
  recompute permission and staging returns, without inspecting live authority.
- Atomically retain successful-step reads and lifetime IDs with the journal,
  files, batch consumption and pending effects in the existing runtime WAL.
  Guest abort retains diagnostics but stages no request. No second authority DB.
- Persist the native `SurfaceSession::request_read` binding before exposure;
  recheck original/current source, grant, owner, operation, resources, epoch,
  expiry and kill state before dispatch and before disclosure. Never reconstruct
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

These obligations require real runtime restart/revoke/owner/schema and offline
replay tests. Engine fixture passes do not qualify them. Product camera reads
remain bounded answer/availability only (no frames, URLs or credentials); FindMy
remains a single-item answer. This extension grants no retention, shared memory,
export permission, physical action, or new catalog operation.
