# Hub wire conformance cases

Each `*.json` file is a shared harness case: `{name, steps:[...]}` with
`send`, `match` (dot-path equality) and `within_ms`. Shape validation is not
behavioral conformance. Unknown fixture labels must SKIP/incomplete, never PASS.

## Manage migration (2026-12-02)

ADR-0031 makes `manage` the management interface. Current cases emit canonical
manage methods and `runtime.manage_step` events. The four name-only legacy
method aliases remain accepted until 2027-02-25T00:00:00Z (exclusive), as specified
by the compatibility alias table in `spec/hub-protocol.md`. This sweep does not
remove or extend that window. Core alias-window tests remain separate from the
canonical conformance cases.

Audit note (2026-12-08): the newer `conformance/hub2/` compatibility
cases deliberately send legacy aliases at the trusted-clock cutoff and removed
Git methods to prove refusal. The private-observation suite also exercises a
legacy read alias under owner authority. These are negative/compatibility
controls, not management clients or restored Git support; retain them through
the dated alias window. Historical archives and signed evidence remain immutable.

The retired Git transfer/export cases now live byte-for-byte under
`conformance/fixtures/hub0/conformance/`, outside suite discovery. They are historical inputs,
not current wire methods, executable current-suite cases, or compatibility aliases.
The receiver's archive-integrity tests read that directory explicitly. Do not
rename an old fetch/push request to a manage method: patches and log tails have
different payloads and persistence oracles. Current patch/tail qualification is
owned by the runtime/router tests; this archival move claims no new coverage.

## Adapter contract

Use iroh ALPN `coglet/hub/0` and u32-big-endian framed deterministic CBOR, with a
maximum frame body of 1048576 bytes. Open one bidirectional stream per request;
subsequent transfer frames with its correlation ID use the same stream. Explicit
numeric `stream` IDs are tooling identifiers, not native QUIC stream numbers.
`finish:false` keeps a send open; `finish:true` sends FIN. Read credit/chunk/end/
reply frames in order and finish after the terminal reply; never reuse a stream.
The helper must preserve uint64 values exactly.

Case-level `peer_role` is the harness role: `device` drives a router under test;
`hub` drives a device. Hub-role cases require `hub.reverse-stream`: the device
dials its pinned router, then the harness opens operations on that connection.
A direct inbound connection is not a substitute. `fixtures` names isolated
`hub.<case-name>` setup; advertise it only after implementing its provisioning
and post-run oracles. No test-only provisioning methods belong on the ALPN.

## Isolated fixture provisioning

Each case starts fresh, never with production enrollment. Test-only Ed25519
seeds are coglet `01`, router `02`, device `03`, each repeated 32 bytes. Never
use them in deployments. The runtime fixture helper owns the actual signed
setup and grants.

- Default: enrolled device, pinned router, exact delegation/grants, one stopped
  coglet, executed step zero, empty inbox and no queued work.
- Enrollment cases start unenrolled with an open window and correct-device
  invite `11` repeated 32 bytes, except explicit negative controls.
  Reconnect starts allowlisted without a session selection; start-before-enroll
  has not negotiated.
- Lifecycle: a loadable guest with all manifest capabilities; the missing-
  capability control withholds one capability.
- `read-grant-is-not-write`: only `manage.read` is granted; `/data/test.txt`
  contains `original`. Protected-path cases have method authority but no path
  authority for traversal/inbox. Stale-snapshot write rejects before admission.
- `pause-single-step`: a running counter guest with completed step zero. Pause,
  then an empty queue yields a recorded `runtime.manage_step` wake and commits
  step one. `single-step-requires-pause` starts running.
- Inbox: stopped coglet whose idle boundary drains immediately. Exact retries
  return the durable receipt, not another line. Post-run oracles parse JSONL and
  require one ABI inbox message with matching id/sender/event, index zero, and
  one escaped payload newline, not a split record.
- Boundary/backpressure: hold a bounded in-progress step; cancel queued append
  before the boundary and require no append plus a cancelled receipt. The
  backpressure fixture holds 256 mutations and admits no extra request.
- Receipt isolation: operation `88` repeated 16 bytes belongs to another actor;
  cross-owner and unknown requests have indistinguishable not-found errors.
  Missing grants alone are not this ownership control (ADR-0032).
- Event relay: watermark zero, identical batch accepted once, sequence two is
  a gap. Expired actions never dispatch or produce a later action outcome.

`read-*` and `status-*` authorization controls share the pinned transport peer,
but differ in local scope. Ticket `77` repeated 16 bytes belongs to the router
actor in the actor-isolation case, has ended in the ended-ticket case, and is
absent in missing-ticket. All reject before disclosure. The allowed control
uses ticket `66` repeated 16 bytes with exact actor/method/path authority.

## Publication/rewrite fixture contract

`publish-rewrite-{record-and-replay,failure-no-promotion,substitution-rejected}`
requires `hub.publish-rewrite-oracle`. Enrollment alone is not acceptance.
The local hook invokes the router build/propose API and drives the signed patch
through the normal receiver, waiting for terminal publication and replay.
Unsupported hooks must SKIP.

The positive case uses an ABI-valid NaN-producing guest, records actual source
and rewritten digests, verifies provenance and patch signature binding, then
replays with compilation/rewriting disabled. Failure cases preserve prior live
code; substitution of original bytes or missing replay blobs must fail closed.
These fixture contracts do not qualify an engine/architecture by themselves.

## Required stateful observations

Adapters expose test-local journal/dispatch observations outside the wire, or
an explicitly granted manage snapshot, to prove once-only effects, inbox line
counts and audit origin. Both reference and mock must use the same cases and
oracles. A success reply or skipped oracle is not evidence of those effects.

The real receiver runner is `crates/coglet-runtime/run_receiver_conformance.py`;
its subset and full-oracle requirements are explicit there. Retired export
cases are excluded, not credited as passing. Current router event subsets run through `crates/coglet-hub/run_conformance.py`;
the mock/reference 2.0 suite uses `crates/coglet-mock/run_router2_conformance.py`.

## Regeneration and tests

With `spec/tests/requirements.txt` installed:

    python3 spec/messages/hub/generate.py
    python3 spec/messages/hub/vectors.py
    python3 -m unittest discover -s spec/tests -v
    python3 -m unittest discover -s conformance/tests -v

Generators are deterministic. No historical signed Git archive, source-pin
baseline, or captured trace should be edited merely to make a vocabulary scan
empty. New trace fixtures must come from real current execution and carry their
own producer/digest provenance.
