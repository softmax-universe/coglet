# Originating native guest-read return (Rust embedding contract)

This additive opt-in contract accompanies [ABI 1.2](abi-1.2.md). It changes no
Wasm import, wire message, catalog operation, history API, or default execution
path. It authorizes neither household reads nor activation. Products retain
their own authorization and rollout gates.

## Named API and exact association

A trusted originating native supervisor can call
`RuntimeService::register_guest_read_return(GuestReadOrigin, boundary)` on its
exclusive runtime owner, after the original guest request is pending and before
terminal publication. The origin contains `coglet`, `surface`, `read_id`,
`correlation_id`, `capability`, original `deadline`, `owner`, `source_epoch`, and
`item_id`. Its query arguments MUST equal the original closed
`{owner, source_epoch, item_id}` map. The framework checks the original pending
request, not a caller-chosen current catalog answer. Its immutable source,
installed revision, code and manifest pins are retained internally. A pending
request may already have been dispatched; registration NEVER dispatches it again.
Already terminal, preparing, mismatched, duplicate or over-capacity registrations
fail without returning any value. Unregistered requests reveal nothing here.

This narrow API supports a catalog-validated single-query response containing
matching `owner` and `source_epoch`. The item is bound by the ORIGINAL request;
the API MUST NOT invent a returned `item_id`. It does not make arbitrary outputs,
archives, inbox files, manager reads or historical terminal replies readable.
The callback receives the exact successful ABI 1.2 payload
`{id, ok, snapshot, value}` already durably published to that guest. It does not
receive a second observation or a transformed/synthesized answer.

## Additive exact camera-query association

`RuntimeService::register_guest_camera_read_return(GuestCameraReadOrigin, boundary)`
returns the existing `GuestReadReturnCancellation`. The origin has `coglet`,
`surface`, `read_id`, `correlation_id`, `capability`, original `deadline`, `owner`,
`source_epoch`, `camera_id` and `question`; it has NO `item_id`. It MUST match the
original pending request on this same RuntimeService and source incarnation.
Only `babybear.camera_answer` is admitted, with exactly the closed argument map
`{camera_id, question, owner, source_epoch}`. Camera and owner are nonempty and
at most 256 UTF-8 bytes each; question is nonempty and at most 4096 UTF-8 bytes;
source_epoch is exactly 32 lowercase hexadecimal characters. No normalization,
question omission, invented item identity or second observation is permitted.

`GuestCameraReadReturnBoundary::with_authorized_consumer(origin, release)` has
exactly the bounded synchronous authorization and final-release obligations below.
It returns the SAME already-durable successful guest payload once, in process,
not a history projection or new provider answer. All cancellation, capacity,
uncertainty, final framework authority and deadline fences below apply unchanged.
The framework grants no camera capture, provider access or disclosure authority;
the product caller retains these obligations continuously through final release.
The existing `GuestReadOrigin` and selected-query/FindMy API remain unchanged.

## Product authorization and final ordering

`GuestReadReturnBoundary::with_authorized_consumer(origin, release)` is a
product-owned trusted callback. Before calling `release(consumer)`, it MUST
validate the originating native request association AND fresh disclosure,
current enrollment and current connector authorization. It MUST hold its product
authorization fence continuously through the consumer call. Authorization must
include a non-reusable incarnation to detect owner/source away-and-back ABA;
syntactic owner equality and a registration/cancellation handle are insufficient.
A closed boundary calls no release and receives no private values. The framework
does not implement or duplicate this product policy. An implementation that
unconditionally calls release is suitable only for synthetic fixtures, NOT a
product authorization wrapper.

The framework first performs the unchanged private guest preparation and durable
guest terminal release. It consumes the registration before any fallible WAL work.
ONLY after successful terminal durability, inside the product fence, it rechecks
original/runtime/source/code/manifest/epoch/grant authority, original connection
liveness, cancellation, output gate and monotonic deadline/lease bounds. This
second native disclosure decision is distinct from the earlier guest decision:
a concurrent revoke or expiry during guest persistence can leave a valid guest
reply but MUST suppress native return. Final atomic authority observations,
followed by a fresh clock bound, linearize native return; revocation/cancellation
after that decision cannot retract data already authorized. The product fence
orders its enrollment/disclosure/connector revocations against that decision.
No runtime or product fence is inferred from an opaque token.

The boundary and consumer run synchronously under exclusive runtime/session
custody. They MUST be bounded, nonblocking, non-reentrant and in-process only.
They MUST NOT write answers to files, logs, events, archives or another authority
DB, and MUST NOT perform another adapter observation. Only the originating
consumer may use the answer for the authorized native request. This trusted-code
obligation is not a sandbox for arbitrary host callbacks.

## Terminal, cancellation and uncertainty semantics

Registrations are bounded to the ABI pending-read limit and live ONLY in memory
on one `RuntimeService` incarnation. There is no answer queue, serialized callback,
new journal field, file, log or event. Guest inbox/WAL durability and replay remain
unchanged. Dedicated trace-scoped archives remain diagnostic history APIs, NOT
product return APIs; generic history/manager restrictions remain unchanged.

`GuestReadReturnCancellation::cancel`, or dropping the handle, irreversibly
suppresses native return. It does NOT cancel or resample the original guest read.
A cancelled registration cannot be replaced for that pending request. Terminal
negative/error/unavailable, wrong response owner/epoch, late/expired, revoked,
source/code changes and disconnected original attempts return NO native value.
Adapter error messages/details never reach this consumer. The guest still gets
its ordinary validated or sanitized terminal reply independently.

The registration is consumed once even if the product refuses, calls release
multiple times, or its consumer panics. Duplicate/late transport replies cannot
reinvoke it. Exactly one invocation is guaranteed only for a successful original
terminal with a still-live matching registration and all framework/product
checks passing at final release; all uncertain cases are at-most-once, never
replayed. Crash/restart, uncertain WAL writes or process loss discard callback
custody. Reopen MUST NOT reconstruct it or use private history to fill the gap.
The originating supervisor must treat absence as uncertainty/unavailable, not as
permission to repeat the observation. A new process or owner incarnation requires
a separately authorized NEW native request; an old handle cannot authorize it.

## Executable qualification boundary

The runtime's selected-query return tests must drive actual staged guest reads,
SurfaceSession replies and existing terminal durability, with synthetic values
only. Required controls include exact payload equality, ordinary guest reply,
zero second adapter reads, unregistered refusal, forged origin fields,
owner/epoch output mismatch, fresh product denial/ABA, runtime revoke/ABA,
cancellation, late/duplicate/restart, errors and final-fence ordering across
persistence. Existing guest-read archive/replay and manager-isolation tests remain
mandatory. These fixture proofs do not qualify any product authorization wrapper,
private provider, Mini parity, physical device or default product activation.
