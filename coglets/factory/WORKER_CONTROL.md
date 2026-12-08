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
