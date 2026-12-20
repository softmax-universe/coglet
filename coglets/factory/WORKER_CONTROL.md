# Aurora source-worker transport

`coglet_factory_host::{AuroraWorker, WorkerJob}` is an explicit native effect
adapter for the current Aurora Cards/Runs API. It does not reuse the older Board
adapter's manually claimed lease. Aurora dispatches the configured worker; this
adapter neither claims that worker's lease nor posts its completion.

Required invariant: the embedding authenticates/admit-pins the original ticket,
reserves a finite bound on all in-flight spending, provides a continuously valid
clock mapping, and configures a source-only execution profile before submission.
The profile must enforce source/context access, deadline and spending at actual
execution/provider admission, including queue delay. An ordinary general-purpose
worker profile plus instructions is NOT that enforcement. The transport's Aurora
runtime/cost caps and post-reply deadline check are defense in depth, not a
replacement for those fences. It must not be enabled on `bb-cogent` before that
embedding is qualified. This library has no enabled/default deployment.

The source-only projection is deliberately narrower than a complete draft ticket:
immutable target/base, source-registry reference, goal, acceptance, edit roots,
original ticket/revision and fixed limits. No context payload, manage access,
model/provider/board selection or arbitrary metadata is accepted. The embedding
must not create this projection from private observations without disclosure
approval. There is no automatic currency conversion (the projection is USD).
This does not implement the six draft ticket operations or add router framing.

Suggested mechanism: durably retain the exact job before `submit`, then reuse it
across process reopen. Both deterministic card ID and idempotency key derive from
all immutable fields. An exact read precedes create, and another exact read must
confirm creation. A network/auth/unknown response is uncertain, never absence or
a worker failure. A lost create reply is reconciled against the original card.
A collision or changed job/routing/model/budget binding refuses. A terminal card
is not a reason to create replacement work.

`poll` requires a complete run inventory containing at most one attempt. It never
selects a newer successful sibling after a retry/release. A successful result must
be a completed run on a passed done card, with a closed `factory_candidate` in
that run's structured completion metadata. The result binds request digest,
ticket/revision, target/base and actual run UUID. Files are bounded source-patch
bytes under requested `/code/` roots, not signatures, compiled-build provenance,
gate evidence or a promotion capability. No remote summaries/logs/errors enter a
result. Expiry suppresses candidate publication but does not certify cancellation,
quiescence or release of in-flight budget. No cancel/retry mapping is invented.

Feed a returned source patch through the embedding's original-source snapshot and
scoped source capture, trusted `Builder`, native `Operator` gates, committed
Factory completion and original `PendingFactoryEvaluation`/protected issuer.
Only the Optimizer may then request policy/approval/promotion/probation/restore.
Neither the transport nor worker may sign or promote. Native adapters still land
through their product release process. `bb_quality.py` remains in service until
a qualified installed Optimizer replaces it.

## Protected native source disclosure

`SignedSourceJob::verify(original_job, signed_envelope, operator_public_key)`
checks the closed Ed25519 packet used by the protected native executor in
[`daveey-hermes-worker-daemon@50194bf`](https://github.com/softmax-universe/daveey-hermes-worker-daemon/blob/50194bf37b7edbad6aac7556007ecd5144980f04/docs/factory-source-executor.md).
The public key MUST come from protected embedding configuration, never the ticket
or worker. The original issuer must authenticate/admit the ticket and authorize
all disclosed bytes before signing; successful verification is not that admission.
This library neither creates an issuer nor reads a repository, context ref or
host path. Source files are an explicit bounded map: 1..32 `/code/` files,
131072 decoded bytes total, no deletion, overlapping paths or `/data` access.
Disclosed context source can be outside edit roots; candidate edits cannot.

Use `AuroraWorker::submit_source` and `poll_source` with that retained packet and
native `bb-cogent` assignee. They retain the unchanged job-derived identity, put
the exact signed envelope in `metadata.factory_source_grant`, and require its
exact readback on every submit/poll. Lost-create recovery, expiry, original-run
checks and candidate scope checks are shared with the unsigned transport. A
changed/missing grant, signed-to-unsigned downgrade or different assignee refuses;
none creates replacement work. Persist both original job and envelope BEFORE I/O
and reverify against the same protected key on reopen. Do not mint a new deadline
or signing decision to recover uncertainty. Replies are capped at 1 MiB to fit
bounded source plus duplicated card/run completion projections; over-limit replies
remain uncertain rather than truncated. The worker's separate protected profile,
physical one-shot reservation state and OAuth-only owner remain required.

The checked-in synthetic UTF-8 fixture was independently signed with Python and
accepted by the actual daemon verifier. Focused tests exercise real loopback HTTP,
maximum disclosure/patch sizes, issuer/signature/job/source mutations, pre-network
refusal, lost-create/reopen and changed-disclosure refusal. They are NOT production
ticket authority, hosted provider, promotion/probation or BB acceptance evidence.
No deployment is enabled and `bb_quality.py` is unchanged by this transport slice.

## Public contract provenance and tests

Pinned implementation:
[`softmax-universe/daveey-hermes-control-plane@46e64b4864f237af6e78acc3f45102986b72ff08`](https://github.com/softmax-universe/daveey-hermes-control-plane/tree/46e64b4864f237af6e78acc3f45102986b72ff08).

- `hermes_control_plane/routes/_cards_schemas.py:14-61`: closed create request.
- `routes/_cards_mutations.py:129-184`: `POST /v1/cards`, explicit IDs and
  idempotency replay (a replay does not itself compare original request bytes).
- `routes/_cards_queries.py:485-587`: `GET /v1/cards/{id}`, complete run history,
  card/run identity and structured completion. Other envelope content is ignored.
- `_leases_lifecycle.py:270-399`: lease-fenced completion, `done/completed`,
  run-scoped completion and typed card completion outcome.

`host/tests/worker_control.rs` is an independent loopback contract fixture derived
from those sources, not a recorded hosted interaction. It executes real HTTP via
the public adapter, lost-create/reopen/result recovery, complete-history and
attempt refusal, immutable binding checks, malformed/foreign/scoped-patch refusal,
size bounds, HTTP/auth uncertainty and expiry across publication checks. It never
uses private CP tables, production credentials or paid inference. The owned
`check.sh` discovers these tests and retains the original Factory/Board/runtime
suites. Hosted Codex, whole-machine loss, hard budget/deadline enforcement, native
build/promotion and BB end-to-end qualification are separate, still required
acceptance; this transport test is not evidence for those claims.
