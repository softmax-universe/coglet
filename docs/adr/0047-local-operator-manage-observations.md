# ADR-0047: Bounded local operator manage observations

- Status: Accepted and shipped (`coglet-cli` attach observations, PR #235 merged); implementation qualification separate
- Date: 2026-11-29
- Authors: Coglet contributors
- Related PR: PR containing this ADR; PR #235 retains dependent attach acceptance
- Supersedes / superseded by: narrowly extends ADR-0018; no other supersession

## Context

[ADR-0031](0031-manage-port-and-filesystem-patches.md) requires a manage client,
including CLI attach. The [hub protocol](../../spec/hub-protocol.md) reserves
runtime calls to the router. [ADR-0018](0018-local-operator-control.md) provides
the correct authenticated local socket but its closed operation catalog and
result union cannot carry manage observations. The CLI must not load the router
key, call a device directly, or invent a transport alias. This is a decision
proposal only: dependent schema/spec/implementation changes wait for its merge.

## Decision

### Same local seam; two read-only operations

Keep ADR-0018's AF_UNIX socket, protected state directory, server and client
peer-UID checks, service-UID-only access, local provisioning and no remote
listener/proxy/forwarding. There is no new iroh method or ALPN. Only the router
holds its node key and dispatches runtime requests.

Add a separate closed local envelope version **`local-2`**, with exactly two
operations: `manage.read` and `manage.tail_log`. Existing `local-1` operations and
responses remain unchanged and do not acquire these operations. The future
schema change lives under `docs/adr/local-operator/`, not the frozen hub registry.

The envelope has exactly `version`, `operation_id`, `timeout_ms`, `op`, `params`.
IDs retain the common 32-lowercase-hex grammar; timeout is 1..300000 ms. Each
params object contains exactly `device`, `target`, and `read` or `tail`:

- `device`: existing node ID; `target`: existing coglet ID. Resolve both through
  explicit trusted local provisioning; caller strings are selectors, not grants.
- `read`: the current hub `hub-read-params` object (`path`, `offset`, `limit`),
  with its exact current limits and canonical-path rules; maps only to
  `manage.read` for that target.
- `tail`: exactly `{from_offset: uint64}`; maps only to `manage.tail_log`.

No actor, ticket, key, delegation, raw downstream envelope, build profile or
arbitrary endpoint address is accepted. No write, patch, pause, step, install,
start, enrollment, grant mutation, code/history export or arbitrary command is
added by `local-2`. Attach is observation, not implicit control or execution.

### Authority at admission and disclosure

The authenticated service UID must have an explicit locally provisioned mapping
to the original downstream actor and exact **non-ticket** observation grants.
Require current target/device binding, enrollment, policy/kill-switch checks,
method and path scope, and applicable generation/delegation/expiry checks. A
read grant never implies tail, nor the reverse. Never synthesize authority from
UID equality, a successful status call, a delegation ID or kernel privileges.

For read, authorize the exact path (including separately authorized `@step`
observations). For tail, enforce the existing runtime rule on every historical
log path whose entries can be disclosed, not just the most recent append. The
router enforces its local actor scope and preserves it downstream; the runtime
still enforces all existing method/path and stream credit-time checks.

Persist the original mapped actor, exact target/device and applicable authority
generation pins with admission. Recheck the same identity and current authority
before dispatch, while granting downstream credit, before committing a successful
observation, and immediately before any local disclosure, including retries.
Changed mapping/generation, revoked/expired scope, missing trusted clock or lost
binding fails closed without disclosing cached private content. Never rebind an
old ID to a new mapping. A pre-disclosure denial uses the common
`permission_denied` error and does not rewrite a retained successful receipt.

### Bounded response, not a second streaming protocol

Retain ADR-0018's one length-prefixed UTF-8 JSON request and one response per
connection, strict closed fields/duplicate-key rejection, 1..1048576 byte framing
bound, finite parser/connection limits and no unsolicited traffic. Reject lengths
before allocation. No Unix-side credit protocol or unbounded follow connection.

A successful read result is exactly the existing `hub-read-result` object:
`step`, `snapshot_hash`, `text`, `next_offset`, `eof`. Enforce the current read
limit and at most 65536 UTF-8 bytes of text in this local profile; reject an
unrepresentable downstream response rather than silently truncating it.

A successful tail result is exactly `{hex, next_offset}`. `hex` is lowercase
hex for the exact concatenated runtime stream bytes, at most **65536 decoded
bytes** (empty is legal). `next_offset` is the original downstream cursor, checked
for uint64 overflow and consistency with byte count and requested offset. Do not
parse/rewrite JSONL, discard partial lines or invent an EOF/rotation guarantee.
The router uses the existing encrypted downstream credit/chunk/end protocol and
bounded buffering; upstream receives no bytes until downstream terminal success
and the local atomic result commit. Empty-at-highwater is a bounded observation,
not an unbounded follow promise. Advance a CLI cursor only after a complete,
successfully validated local response. Follow mode, if offered, uses new operation
IDs and bounded separate requests; it stops on denial/error and never restarts
from zero or silently skips offsets.

A `local-2` response contains exactly `version`, `operation_id`, `op`, `receipt`,
`result`, `error`. Version is `local-2`, operation ID matches the request; receipt
and `op` match the original request, with `op` restricted to the two operations.
The closed response union binds each successful result shape to that `op`.
The receipt
is the existing local admin `hub-mutation-receipt` or null for pre-admission
errors. An applied receipt has non-null operation-selected result and null error.
Queued/cancelled/failed receipts have null result; failed error equals receipt
error, otherwise error is null. A pre-admission or pre-disclosure error has null
receipt/result and a common error. The admin `step` is not a runtime step; a
read's own `step` remains the original runtime observation. Missing/foreign target
and unauthorized lookup reveal no cached observation or existence distinction.

### Original observations, private custody and bounded failure

Retain ADR-0018's durable `(UID, operation_id)` admission, immutable normalized
intent digest excluding only `timeout_ms`, original receipt, admin commit sequence,
capacity refusal before dispatch and no ID reuse/eviction. The digest includes
version/op/params. Same ID with changed intent conflicts. A successful retry,
authorized afresh, returns the **original observation**, never a new sample.
Use a new ID for a new observation. Downstream correlation IDs are deterministic
children, persisted before dispatch; retries do not borrow another observation.

Private output MUST NOT enter receipts, admission/audit records, errors, metrics
or normal logs. Atomically commit successful observation bytes and receipt in a
separate protected private-result table in the same transactional store. Require
service-UID ownership, mode 0600 storage under the 0700 state directory (including
WAL/sidecars), bounded per-result allocation and an explicit configured aggregate
quota; reserve quota before dispatch. Retain retrievable payloads with their IDs; quota exhaustion
refuses new work, not eviction or authority relaxation. Local revoke, mapping
replacement, applicable generation change and explicit trusted retirement of a
target's local provisioning atomically delete affected private-result rows with
the authority update. Discovering expired/revoked authority during an operation
likewise deletes its payload before completing denial. Preserve the original
non-private receipt and ID/digest tombstone permanently; never recycle the ID or
resample a purged result. Such retries return pre-disclosure permission_denied,
even after a newer grant is provisioned. This is logical deletion from active
storage, not secure erasure of backups/filesystem history. Trusted retirement here
means removal of the exact UID/target/device mapping by host-local provisioning,
not a new remote or local-2 operation. Release reserved payload quota on any
failed/cancelled operation and on purge; do not release permanent receipt/ID
capacity. This narrowly extends ADR-0018's retained-result rule to private
observation storage; it does not permit private audit content. Authorized exact
retries are the only API retrieval seam. Same-service-UID processes can also read
the protected store directly: these permissions do not isolate administrators
sharing that UID. Never accept a caller-supplied cleanup command.

A complete downstream error produces a failed local receipt with the same common
error code and retryable flag, a fixed code-derived public message, no details,
no private payload and no fabricated cursor. Never copy downstream text or details
into a local receipt/audit/error. An authority denial after admission and before
commit is a failed permission_denied receipt, not a pre-admission rejection.
Do not treat admitted
or partial chunks as successful output. Transport/unknown-read outcome or restart
between dispatch and atomic result commit terminalizes the original read as
failed `unavailable`, with no resampling or guest entry. Already committed results
survive restart unchanged. There is no downstream effect to replay or compensate.

At first admission persist the first timeout_ms and a trusted-monotonic deadline
measured from that admission, including queue time. Excluding timeout_ms from the
intent digest permits a retry to wait for a different caller interval; it never
alters the persisted worker deadline. Dispatch uses only the remaining interval
(rounded down to whole milliseconds), never the original full timeout again.
Zero remaining time fails the original operation as deadline_exceeded before
dispatch. A downstream empty successful tail is accepted only if terminal success
and the result commit occur before the local deadline; local expiry wins otherwise.
Restart without a provable monotonic epoch fails unfinished work unavailable,
without resampling. Timeout/disconnect ends the caller's wait, not permission to
disclose or repeat a read. The admitted worker has that finite deadline and bounded buffers;
it cancels/drains downstream transport and releases credit/budget permits on
expiry/cancellation, then records failure without partial output. Retry can query
the original queued/terminal receipt but cannot extend that worker's deadline.
No new local cancellation operation is introduced. A cancelled transport must
never leave an unbounded background tail. Storage/authority failure after reading
prevents successful commit/disclosure; a recoverable original record stays
fail-closed until its failure can be durably recorded. No coglet file mutation,
wake, synthetic event or guest reasoning is performed by these observations.

Before admission reserve at most one local-2 tail and one local-2 read per
authenticated downstream peer, plus a configured aggregate limit no greater than
16 local-2 workers (operators may lower it). Saturation returns pre-admission
resource_exhausted without consuming the new local ID. These limits never bypass
the common per-peer scheduler or its two-transfer cap; the single local tail
cannot reserve both patch/tail slots. Release every slot on completion/failure,
including cancellation drain and restart terminalization. If downstream capacity
still refuses an already admitted request, record a terminal failed local
resource_exhausted receipt with retryable preserved. This intentionally consumes
the LOCAL ID under ADR-0018, even if the downstream peer consumed no request ID;
a future observation requires a new local ID, never reuse of the failed one.

## Alternatives

- CLI impersonates the router or calls devices directly: splits key/provisioning
  authority and violates the runtime caller restriction.
- New remote API, socket proxy or continuous Unix stream: adds identity/framing
  and cancellation machinery beyond the bounded local attach requirement.
- Ephemeral fresh sample on every retry: contradicts original-observation custody
  and can silently advance a tail cursor after a lost response.
- Put private bytes in the durable audit: violates ADR-0018 confidentiality.
- Add every manage operation at once: unrelated authority expansion; read-only
  attach needs only the two independently granted observations above.

## Consequences

Only same-service-UID operators with explicitly provisioned observation authority
gain access; host access is not blanket runtime permission. Private-result storage
adds a bounded protected data-retention obligation and may refuse new reads under
pressure. Existing local clients/operations remain unchanged. The router remains
the only runtime caller and retains its keys. No dependent implementation or
conformance is claimed by this docs-only proposal; schemas and CLI support follow
only after reviewed merge. No changes to ADR-0031 patch semantics or wire grants.

## Verification

Docs-only gates: `python3 scripts/check-assets.py`, offline Markdown link/fragment
validation and `git diff --check`; no implementation test is claimed here.

Dependent implementation MUST name and execute:

- `operator_attach_peer_uid_and_no_remote_listener`: same socket/server checks,
  wrong UID/missing credentials/mapping and no direct CLI device connection.
- `operator_attach_closed_envelope_and_bounds`: both versions, unknown fields/ops,
  actor/ticket spoofing, duplicate keys, byte limits, malformed cursor/UTF-8.
  Require op/result pairing and reject a read result labelled as tail or vice versa.
- `operator_attach_exact_scope_and_disclosure_recheck`: method/path isolation,
  historical log paths, foreign/unknown target, generation/revoke/expiry/kill and
  no-clock controls at credit, commit and cached-result disclosure.
- `operator_attach_original_observation_retry`: real encrypted runtime read/tail,
  exact bytes/cursor, dropped response/reopen, immutable ID/digest, and no resample.
- `operator_attach_private_result_atomicity`: result/receipt crash windows, private
  sidecar permissions, quota refusal, no private receipt/audit/error/log payload.
  Include revoke/mapping/generation purge with permanent receipt tombstones,
  quota release on failure/cancel/purge, and malicious downstream error details.
- `operator_attach_deadline_and_credit_cleanup`: partial chunks/error/restart,
  disconnect/expiry, no emitted partial result, unchanged cursor, terminal original
  failure and recovery of every occupied downstream budget slot.
  Include queue-time deadline expiry, retry timeout changes, one-tail/one-read
  peer and aggregate caps, and downstream resource_exhausted local-ID semantics.
- `cli_attach_read_and_tail`: real local socket through router to actual runtime,
  restart cursor continuity and no implicit pause/start/write/event/guest step.

These are future acceptance requirements, not passing tests or approval evidence.

## Approval

ADR-0047 was reserved by the owning orchestrator. Reservation is not contract
approval. Acceptance requires separate-session independent exact-head review,
green required docs CI and merge through main's merge queue. The accepting PR's
review and merge records supply approval; this text alone does not.
