# Router 2.0 refusal subset (full group remains pending)

The shared router2 registry runs nine supplemental refusal cases against both
reference Kernel and MockHub. Reproduce inputs with
`python3 crates/coglet-mock/generate_router2_refusal_cases.py`; run them together
with the other current 2.0 cases using `run_router2_conformance.py`.

The raw peer does not call Session request validators or synthesize replies.
Each refusal must leave every user table in an independently reopened read-only
SQLite transaction unchanged. Cell types and exact bytes are retained. Explicit
positive controls are checked independently for exact peer, consumed invite hash,
grants and health metadata; they may not alter unrelated tables. This is a logical
SQLite observer, not a daemon crash test or byte-identical SQLite-file proof.

Three version cases prove obsolete-only 0.1/1.0 offers do not consume invitations,
no operation is admitted before negotiation, mixed 1.0+2.0 selects exactly 2.0,
and obsolete re-enrollment cannot downgrade an existing 2.0 connection. These
require canonical full failure objects and terminal EOF, not just matching a code.

Six removed-Git transport regressions send historical push/fetch requests (and
an explicitly constructed unknown `hub.git.refs` request) before and after
negotiation. They require the actual correlated, nonretryable
`invalid_argument` frame with canonical message and no extra fields, exact EOF,
no durable effect, followed by a real 2.0 positive control on the same link.
These well-framed removed methods are distinct from malformed framing, which
still requires reset1. The raw peer and neutral vectors do not normalize producer
errors or restore removed methods. Their success remains supplemental, not a
replacement for any original activation/publication acceptance case.

Thirteen additional runtime-facing cases use `router2_manage_peer` and the
actual `DeviceHandler` on each backend's enrolled encrypted connection. Frames
are written raw in the router-to-device direction, without client normalization.
The runtime responder `Session::with_clock` receives its own fixture clock:
exactly 1803513599 (one second before the independently pinned spec cutoff),
1803513600 (the cutoff), or unavailable. Setup uses a valid setup clock until
signed install is complete; then the selected alias clock is held for every
operation under test. DeviceHandler's separate authorization clock remains valid
at 1800000000, so unavailable alias time is not simulated authorization expiry.
These are trusted local fixture clocks, not JSON fields or requester clocks.

Before cutoff, `debug.read` discloses the independently expected exact committed
read under canonical grants, and `debug.write` followed by same-ID `manage.write`
proves one canonical original request/intent/scope/receipt and two audit records
(queued/applied), with no second WAL append. At cutoff and with missing Session
time, all four debug aliases require the actual canonical correlated nonretryable
`invalid_argument` frame and EOF, with no extra fields.
Every negative first proves canonical read admission, then verifies exact
original WAL bytes and every table in independently reopened read-only authority
and router SQLite snapshots. A fresh raw stream on the SAME connection must
still return the exact canonical read after the refusal, before clean peer EOF.
Three runtime-direction removed-Git cases apply that same observer/control.
No observer opens the WAL via production recovery before these comparisons.

Seventeen further supplemental cases extend that runtime direction:

- One scoped `debug.read` positive uses a genuinely provisioned actor+ticket.
- Fifteen before-cutoff denials cover wrong-actor, ended-ticket, missing-ticket
  and read-only-actor method isolation across read/write/pause/step (read-only
  `read` is deliberately not a denial). Every alias refusal is followed by the
  canonical spelling with the SAME operation ID and otherwise identical request,
  then an authorized canonical read on the same connection. All denials require
  exact non-disclosing `permission_denied` objects, no original WAL append, and
  unchanged independently reopened authority/router tables. All four canonical
  methods were actually granted before ending the fixture ticket;
  a read-only scope is not mislabelled as a revoked mutation grant.
- One native WAMR case sends `debug.pause` and `debug.step` before cutoff under
  canonical-only grants, then retries each with its same-ID canonical spelling.
  The responder Session time is explicitly 1803513599 after valid signed setup;
  the independent DeviceHandler authority clock remains 1800000000. The original
  replies must match exactly and both retries must preserve original WAL bytes.
  The neutral Python model and retired original-WAL reader require one real
  counter step, one canonical `runtime.manage_step` wake/journal/log, and exactly
  two canonical receiver operations with four queued/applied audit records.
  Counter execution is native; publication provenance remains synthetic setup.

Twelve additional `refusal-router-alias-*` vectors now exercise the ROUTER
responder's own Session clock on both listeners. A feature-gated trusted-local
MockHub constructor and equivalent reference adapter inject alias time independently
of the Kernel authority clock (still valid at 1800000000). Defaults keep using
system-clock Sessions. Each of read/write/pause/step is sent raw in the
DEVICE-to-router direction at 1803513599, at 1803513600, and with unavailable
time. Before cutoff the canonicalized alias reaches the normative wrong-direction
`permission_denied`; at cutoff/unavailable time it receives `invalid_argument`.
The SAME-ID canonical spelling then receives `permission_denied`, followed by a
successful health operation on the SAME connection. Each refusal requires the
whole canonical error object, terminal EOF and exact unchanged independently
reopened all-table SQLite snapshot. The health control's exact durable metadata
and final grants/enrollment are independently checked. These wrong-direction
cases intentionally do NOT claim authorized manage execution, grant-generation
or delegated-authority proof, WAL/native execution or Kernel sender dispatch.

Three further manage.read authority-lifetime controls run through the actual
DeviceHandler on both backends (`manage-read-expired-scope`,
`manage-read-stale-generation-scope`, `manage-read-revoked-grant`). Each denial
must be the non-disclosing `permission_denied`, followed by a successful actor
control read/status on the same link. Expired scope: genuinely provisioned with its
own expiry equal to the authority time. Stale generation: provisioned at
generation 6 against pinned 7. Revoked grant: a durable tombstone at generation 8
is committed through `Authority::revoke_grant_in` after install, with the live
handler refusing on its next check. Delegation revocation is covered by
`manage-read-revoked-delegation`: a durable `Authority::revoke_delegation` after install makes both a previously valid
scoped manage.read and the legitimate actor's hub.status `permission_denied` on the live link (every method
rides the runtime boundary's delegation check), with the WAL independently verified unchanged; a mutant without the
revocation fails on both backends. Delegated-signer controls are still not covered.

`removed-method-and-version-refusal` stays in `additional_pending`. The current
typed removed-Git/cutoff refusals qualify those specific vectors, not the whole
group. Still needed: further delegated and grant-generation/expiry/revocation
authority controls. Current debug.* names are temporary dated aliases, not
unconditionally removed methods. This raw accepted-connection sender seam
does not qualify Kernel sender-policy dispatch, publication, crash, or native
execution. The runtime setup uses synthetic code/provenance and a synthetic state producer.

Neither this tranche nor a passing implemented subset closes whole-card
acceptance; the runner continues to return INCOMPLETE while any group is pending.
