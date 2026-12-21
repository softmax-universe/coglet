# Factory DB guest and runtime qualification — in progress

ABI 1.1 is explicitly opted in (ADR-0035). Plain ABI 1.0 loaders still reject
`coglet_v0.db`. The borrowed runtime service path now executes DB steps, publishes
full-state decisions through the WAL, and replays recorded DB results offline.
**Milestone D is not yet qualified or landed:** hosted exact-head required CI,
and final independent review remain gates. No live deployment,
production operator-approval adapter or external dispatcher is certified here.

## Repository and schema

- Portable schema source `migrations/0001.sql`: objects, relations, semantic
  events, work_queue, outbox and schema_migrations. Semantic JSON is opaque text;
  outbox payloads retain canonical profile-CBOR identity. No guest SQL or DDL.
- Repository `get_object`, `query_objects`, `get_relations`, `create_object`,
  optimistic `update_object`, `append_event`, and dedicated `enqueue_outbox`.
  Replies are provisional until host step completion; propagate every error.
- Bounded pages retain host revision and authenticated opaque cursor. Application
  ULIDs use supplied timestamp/entropy; ABI action/correlation IDs remain
  32-lowercase-hex. No ambient time/randomness, LLM or executive.
- `factory.inspect` reads one object. `factory.transact` is a deterministic probe,
  not a product executive: supplied IDs/time select get/query/relations, optimistic
  update, semantic event append and outbox enqueue in one host step. Its payload
  reports bounded first-page peer/relation counts, not exhaustive scan totals.

## Private capability synthesis

An embedding can opt in by provisioning the protected
`factory-capability-policy` object (type `policy`, status `active`).
Its JSON pins one authenticated `owner`, a `reply_sender`, the LLM
`model` route, and a map of advertised `primitives`. Each primitive
has a `description` and named `observed_bindings`. A binding is a
complete argument tuple derived by the embedding from observed data,
for example:

```json
{
  "navigate": {
    "description": "Move to an observed waypoint",
    "observed_bindings": {
      "entry": {"point": "loading area"},
      "exit": {"point": "inspection station"}
    }
  }
}
```

Submit through the authenticated `runtime.inbox` route with enclosed
kind `factory.ticket` and payload `{"capability":"<request JSON>"}`.
The request JSON contains `ticket` (32 lowercase hex), `goal`,
`skill_name` (up to 64 lowercase ASCII letters, digits, dots, underscores,
or hyphens), and `expires_at` (absolute runtime logical time). The sender must match the
configured owner. Submit with increasing source sequences. Factory stores
one request and its latest outcome in `factory-capability-slot`. The current
admission replays idempotently, older sequences fail, and a new request can
replace a terminal result. Every terminal ticket retains an immutable row keyed
by owner and ticket, preventing identity reuse after the slot is replaced.
Non-proposed rows store only the terminal status and an empty payload.
For recipes, the completion log exposes the protected row key as `proposal_id`.
An embedding with repository read access can list rows by type
`factory_capability_proposal` and status `proposed`, then call
`Repository::retained_skill_recipe` with the row key to read the typed recipe
and its ordered, fully bound invocations.

Factory stages an asynchronous `llm.complete` request and a deadline
timer in the admission step. A reply must arrive through the immutable
inbox and match the pinned sender, request ID, and correlation ID. Acceptance
also requires the original policy version and bytes to remain current.
An initial JSON `null` or `impossible` response triggers one composition
reconsideration with a distinct request ID under the original deadline.
The provider returns JSON in `output.text`. A composition selects 2–8
ordered `{primitive,binding}` pairs. Factory resolves each selection to
the complete observed tuple, preserving argument combinations grounded by
the embedding. Factory bounds both the reply and expanded patch to
2 KiB. The catalog is bounded to 4 KiB and 16 primitives, with up to
16 bindings per primitive and eight scalar arguments per binding.
Recursive capability requests are forbidden.

The proposed `memory.skills.recipe.v1` patch targets `memory/skills` and
contains the skill name, a stable skill ID derived from the owner and name,
the catalog fingerprint, and ordered invocations with validated arguments.
It is an inert data proposal for a memory/skills consumer. Execution and installation
require the existing host authority. Capability results use their own slot
and cannot satisfy code-build completion or its issuer. Impossible and
out-of-boundary results are healthy semantic outcomes. Provider failure,
timeout, and malformed responses report degraded health. Owner summaries
use fixed prose with ticket and request IDs in structured fields.

## Target-configured script synthesis

The same Factory coglet serves any embedding (Minecraft, browser work,
robotics). The embedding adds a `target` object to the capability policy and
Factory carries no domain prompt of its own:

```json
"target": {
  "runtime_target": "js-sandbox-v1",
  "target_docs": "API, conventions, examples (<= 12 KiB)",
  "state_schema": {"battery_pct": "number"},
  "primitives": {"drone.goto": {"description": "Fly", "args_schema": {"x": "number"}, "constraints": ["z <= 120"]}},
  "limits": {"max_code_bytes": 4096, "max_trial_steps": 256,
             "allowed_syntax": ["es2020"], "forbidden_tokens": ["eval("]}
}
```

`runtime_target` is an extensible name; `recipe-v1` admits only static recipes.
Any other target admits executable scripts. `forbidden_tokens` are enforced
and `allowed_syntax` is advertised. The policy stays bounded (32 KiB with a
target, 4 KiB without), measured over the entire serialized policy row, including
JSON escaping and whitespace, below the 64 KiB storage envelope. Within that
aggregate bound, at most 32 target primitives each admit a description up to
1 KiB of UTF-8 bytes and an `args_schema` up to 16 KiB of compact JSON bytes.
Constraints remain at most eight nonempty strings of 256 UTF-8 bytes each;
state schemas remain at most 4 KiB and target docs at most 12 KiB. Per-entry
ceilings do not multiply the aggregate policy budget. All profile text is
treated as data in the prompt.

The model may reply `{"outcome":"script","description","params_schema","code"}`.
Factory validates it and proposes a `memory.skills.script.v1` patch:
`kind:"script"`, `id:"learned_<name>"`, `description`, `params_schema`
(`type:"object"`), `target`, `code`, `digest` (`sha256:` plus hex of the UTF-8
code bytes), `max_trial_steps` and the catalog fingerprint. Read it with
`Repository::retained_skill_patch`; `retained_skill_recipe` still returns
recipes only. Loops, persistence, state reads, receipt branching and
parameters are code, so a `requires_new_primitive_or_world_capability` reply
is accepted only for a primitive that is neither advertised nor a control-flow
concept. Otherwise it gets the repair pass below.

Repair is bounded to one pass. A script failing validation, or a bogus
missing-primitive claim, is re-asked once with structured `diagnostics`; a
second failure ends as `rejected`. After a host trial of a retained script, the
embedding can submit the same `skill_name` with
`trial_feedback: {proposal_id, digest, diagnostics}` (<= 4 KiB). Factory checks
the digest against the retained script and runs one repair prompt containing
`previous_script` and `diagnostics`. The result carries `repaired_from`, and a
repaired script cannot be repaired again. Factory never executes code.
Trials and installation belong to the host runtime.

## JavaScript host integration (`sdk/factory-runtime`)

The reusable [Node SDK](../../sdk/factory-runtime/index.mjs) exports `runSkill`,
`trialSkill`, `synthesizeTargetSkill` and `CancelledError`. Node 22 or later is
required; no npm dependencies or provider credentials are needed. Run
`npm test --prefix sdk/factory-runtime` (also required by the docs CI gate).

Required invariant: a Target Profile describes capabilities; it never grants
hardware, browser, filesystem, network or installation authority. The embedding
must provision the authenticated Factory policy, validate arguments/constraints
and current grants in its adapter, and explicitly authorize installation.
`args_schema`, `state_schema` and textual `constraints` are synthesis guidance,
not an SDK schema validator. Never route `ctx.act` directly to an unrestricted
method dispatcher. `factory.request` is denied even if advertised.

Suggested integration:

```js
import {runSkill, trialSkill, synthesizeTargetSkill}
  from '../../sdk/factory-runtime/index.mjs';

const targetProfile = {
  runtime_target: 'js-sandbox-v1',
  target_docs: 'Define async function run(ctx, params). Await ctx.act and ctx.sleep. '
    + 'Use ctx.state() for a frozen snapshot, and stop on cancellation.',
  state_schema: {battery_pct: 'number'},
  primitives: {'drone.goto': {description: 'Fly to an authorized waypoint',
    args_schema: {x: 'number'}, constraints: ['z <= 120']}},
  limits: {max_code_bytes: 4096, max_trial_steps: 256,
    allowed_syntax: ['es2020'], forbidden_tokens: ['eval(']},
};
const result = await synthesizeTargetSkill({
  port, // embedding-owned authenticated Factory port, described below
  ticket: '0123456789abcdef0123456789abcdef',
  request: {goal: 'Visit the waypoint', skill_name: 'visit', expires_at: 100000},
  targetProfile,
  trial: artifact => trialSkill(artifact, {primitives: targetProfile.primitives,
    initialState: {battery_pct: 80}, maxActs: 256, timeoutMs: 1000,
    params: {x: 12}}),
});
// After separate host installation/authorization:
await runSkill(result.patch, {targetProfile, params: {x: 12},
  state: () => embedding.snapshot(),
  act: (op, args, {signal}) => embedding.actAuthorized(op, args, {signal}),
  signal: ownerAbortController.signal,
});
```

The same runtime accepts a browser profile (`browser.click`, etc.) without
changing SDK code. Parameters, snapshots, receipts and results must be JSON data;
functions, class instances, buffers and host errors never cross the realm.
Snapshots are deep-frozen guest copies, refreshed after each awaited capability
reply; retain no reference to embedding state. `ctx.state()` is synchronous and
returns the latest delivered snapshot, not a shared live object. An action's
returned value is the adapter's actual JSON receipt, not a synthesized success.
The host must honor its supplied AbortSignal for effects already in flight:
worker termination cannot undo an external effect or stop arbitrary host code.

`ctx.sleep(ms)` clamps to 0–10000ms. `ctx.signal.aborted`,
`ctx.signal.throwIfAborted()`, `ctx.cancelled` and `ctx.onCancel(fn)` support
cooperative exit; `onCancel` returns an unsubscribe function. `ctx.log(msg)` is
limited to 100 notes of 1024 characters. Capabilities, pending calls, code,
receipts, snapshots, CPU ticks, action rate and invocation lifetime are bounded.
Defaults are 100 actions/second, 10000 total actions, 100ms CPU ticks and a
30-second invocation deadline; the host can lower them through
`maxActionsPerSecond`, `maxActs`, `tickMs`, `timeoutMs`. Persistent skills need
an explicit longer host deadline (at most one hour). Abort permits 75ms for
cooperative cleanup, then terminates the worker and rejects with
`CancelledError`; no further capabilities are admitted. `cancelledCleanly` on
that error distinguishes cooperative exit from forced preemption.

Isolation mechanism: disposable worker, restricted V8 heap, disabled vm string
and Wasm code generation, frozen intrinsic graphs, null-prototype capability
objects, and JSON-only messages. No host function/object is injected into vm;
only realm-local `globalThis` exists. Dynamic import has no loader. `process`,
`require`, `fetch`, `fs`, timers and console are unavailable. This is defense in
depth for synthesized code in a trusted embedding, NOT a proof of "zero escape":
Node explicitly does not define `vm` as a security boundary, and workers share
the Node process. Do not use it to run hostile multi-tenant code or claim OS
isolation. Hard memory/CPU guarantees against engine faults require a separate
embedding execution boundary, not additional vm flags.

`trialSkill` returns `{ok, error, actsObserved, cancelledCleanly}`. It checks
syntax/signature, capability admission, at least one mock action, and either a
finite exit or cooperative cancellation within 100ms after its trial timer.
Forced termination is not a clean cancellation pass. The trial clock starts
when the realm is ready, separately from worker startup. Mock receipts are
`{ok:true, op, args}`; initial state is static. This is a bounded smoke test,
not a proof of semantic task success or physical-output safety. Hosts needing
state transitions or domain assertions supply their own `trial` callback.

The port contract is deliberately private and transport-neutral:

- `await port.submitCapability({ticket, request, targetProfile})` provisions or
  verifies the exact protected target policy, submits `factory.ticket` with
  `payload: {capability: JSON.stringify(request)}` through the authenticated
  immutable inbox, waits under the original deadline, then reads the committed
  retained proposal with `Repository::retained_skill_patch`.
- Resolve only with `{proposal_id, patch}` for that exact owner/ticket/catalog;
  transport failures or impossible/rejected/expired results must reject. The SDK
  checks the script target and SHA-256 digest, not authenticity or grants.
- `request` contains the existing `ticket`, `goal`, `skill_name`, `expires_at`
  fields. `targetProfile` belongs in policy, never the request JSON. Preserve
  source sequence and retry identity in durable host state; this helper is not
  a recovery journal.
- A failed trial produces one new request with `trial_feedback` containing the
  retained proposal ID, exact digest and bounded diagnostics. Its fresh ticket
  is deterministically derived from the initial ticket, so transport retries
  reuse identity. The original deadline and skill name remain unchanged. A
  second failed trial throws; an already repaired script is never re-repaired.
  Factory's own bounded validation-repair pass remains guest-owned.

## Fulfilled-episode habit crystallization

The authenticated capability request also accepts `fulfilled_cluster` (mutually
exclusive with `trial_feedback`). It contains `request_kind`, 1–8
`state_predicates` and 3–16 distinct `episodes`. Each episode supplies an `id`,
`fast_abstained:true`, `request:{kind,params}`, `initial_state` and 1–8
`actions:{invocation:{primitive,args},expected,after}`. `expected` uses the SDK
`ExpectedResult` schema. Factory verifies every prediction against consecutive
observations, requires the same primitive/argument shape, and anti-unifies
varying scalar arguments and Equals predictions against request parameters.
Constants remain constants; ambiguous or unexplained variation, duplicate
requests, unadvertised primitives and non-parameterized scene replays refuse.
Full observation hashes cannot generalize and are refused. Input is bounded to
6 KiB (the entire enclosing request also obeys the existing 8 KiB admission
ceiling). The authenticated embedding confirms episode fulfillment; Factory does
not independently attest external world observations.

State predicates are JSON pointers with an `equals` binding, either
`{source:"literal",value:true}` or `{source:"request",parameter:"site"}`.
These are explicit host-supplied applicability conditions, not inferred universal
claims. For example, three confirmed `navigate(point=site)` episodes with
`site=north,south,east` produce a request binding usable for `site=west`.
The result is retained as `memory.skills.habit.v1`, `kind:"habit"`, readable via
`retained_skill_patch`. Compilation stages no LLM request or timer. Existing
host installation/actuation authority remains mandatory; no new SQL catalog,
wire protocol or auto-install path is introduced.

An embedding installs approved `SkillHabit` data into `catalog::HabitCatalog`.
`decide(request,state,set_aside,slow_planner)` selects a unique matching rule
without a model, or calls the supplied planner once on mismatch/ambiguity.
`SkillHabit::decide` is the lower-level pure rule, returning `None` on abstention.
Its `HabitRun` cursor emits SDK `PredictedAction`s with mandatory expectations;
`advance` verifies each fresh observation before the next action or final
`Fulfilled`. `advance_or_plan` passes `Surprise` to the supplied slow planner
and latches the failed run into abstention. The embedding must acquire fresh
post-action observations, persist the cursor transactionally, and retain normal
SDK action/surprise bans when starting later runs. Current SetAside rule IDs are
checked both at selection and before every action; changing applicability also
abstains. SetAside input comes from the embedding's existing trusted policy
path, not a new unauthenticated command. Native tests assert a new parameterized
instance selects in <10ms, stages zero LLM calls, and exercises refusal, SetAside,
intermediate/final Surprise and explicit slow-planner callbacks. This is not a
physical adapter latency claim.

## Bounded trusted-local tickets

`src/tickets.rs` adds a private work record, not the DRAFT ticket wire protocol.
The embedding supplies an authenticated immutable inbox event `factory.ticket`;
there is no new router method, grant, provider API or raw network guest import.
The protected `factory-ticket-authority` policy object contains a JSON array of
allowed source identities. The event source must equal the envelope owner;
an unlisted source cannot create, mutate, or read tickets. Model decisions and
the generic transaction probe cannot mutate ticket custody or its source policy.

Required invariants:
- Admission, phase changes and original `(source, seq)` receipts commit with the
  enclosing DB/journal step before the host starts the corresponding effect.
- Submit retries preserve the original owner, target/base, goal and deadline.
  Conflicting event-ID reuse, skipped/repeated phases and terminal rewrites refuse.
- Only `queued -> building -> gate_running -> done/failed` is supported. Expiry
  fails closed on further work; no paid work, budget renewal, amendments,
  cancellation, subscriptions or migration authority is implied.
- A done record pins candidate/proposal/report bytes. It is descriptive custody,
  not native evaluation, human consent, a signature, or permission to deploy.
  The protected issuer and original live Optimizer authority must independently
  validate exact committed completion and native evidence before any patch.

Suggested mechanism: store bounded typed records in the existing objects table,
read the exact owner/ticket row after COMMIT, and pass it to the protected local
issuer. The source policy is embedding configuration, never a caller credential.
The default-off router `optimizer-operator` feature supplies `LocalFactoryGuest`
and `FactoryCompletionIssuer`. The local adapter uses the existing immutable
inbox and real runtime DB/WAL path, recovers mutation identities and source
sequences from that inbox, and returns the exact committed guest event receipt.
Result reads are fresh observations; mutation retries retain their original
identity. An admitted-but-not-cut read resumes its original inbox message across
reopen; cached receipt reads still require current source-policy permission.
Admission is bounded to 1 MiB/1,024 inbox messages and 32 guest steps
per command; exceeding a bound refuses rather than pruning custody.

The protected issuer is configured before evaluation with exact Factory code,
manifest, authenticated source, original request and ticket ceilings. It reads
the reconciled committed ticket itself, checks current source policy and exact
native reports/proposal, and only then signs and consumes the original pending
Operator. Factory completion never fabricates human approval or promotes code.

Explicit native tests are
`optimizer_factory_guest_result_approval_and_installed_patch`,
`optimizer_factory_ticket_probation_and_automatic_rollback`,
`committed_factory_issuer_refuses_foreign_unfinished_and_expired_work_before_key_use`
and `factory_local_transport_reads_current_state_and_reconciles_original_receipt`.
The transport also checks
`factory_local_transport_recovers_admitted_read_and_mutation_before_segment_cut`
and `factory_local_transport_refuses_cached_receipt_after_source_revocation`.
The required R3 publication inventory explicitly selects both native loop tests
and the protected issuer controls under `optimizer-operator`; ordinary local runs
without that feature must explicitly select their ignored native-tool tests.
The rollback composition starts a new ticketed turn after the initial healthy
native LKG is stable, retains the original boot-aware source across cold receiver
lifetimes, faults the installed successor through its actual native compute
budget, and lets Kernel select/sign/apply the retained reverse code tree under
that same ticket. It neither rearms a consumed gate nor undoes private data.

Tests still use explicit migration/source-policy/approval provisioning. This is
a bounded trusted-local library composition, not a hosted ticket endpoint,
autonomous source generator, paid build worker, durable reconstruction of lost
Operator authority, Mac/remote embedding or physical-output qualification.

## FSF-3 patch-only engineering service

The opt-in `patch-only` host feature exposes `PatchOnly::handle`: authenticated engineering `ticket.submit` returns an unsigned compiled Candidate in `ticket.result` only after Builder and protected fresh-world simulation pass, including independent guest/world replay. Source/profile/world/tool pins are not request-selectable; no live body, manage client, signer, provider or dispatcher enters the service. Exact retries retain bounded-session success/failure; restart custody stays with the embedding.
The private guest/executive protocol is unchanged. No source generation or installed R3 qualification is claimed. Run `bash scripts/check_m3_world.sh cargo test --locked --manifest-path coglets/factory/Cargo.toml --test fsf_patch_only`; the owned `check.sh` provisions the same isolated tools.

## Actual runtime tests

From repository root, with the pinned toolchain and CMake installed:

```sh
rustup target add wasm32-unknown-unknown
cargo test --locked -p coglet-runtime --features native-engine \
  --test factory_database --test database_service -- --test-threads=1
```

`real_wamr_runs_actual_factory_guest_end_to_end` compiles this Rust guest for
`wasm32-unknown-unknown` with a 16 MiB maximum, checks that imports are exclusively
`coglet_v0.*` (no WASI), and applies the existing NaN-canonicalization qualification
rewrite. It uses the real Factory catalog and host-approved migration flow,
including snapshot, isolated trial restore and code/schema compatibility pins.
The migration runner owns `schema_migrations`; the test omits that table's DDL
from the portable schema source before submitting the migration.

`mock_runs_factory_repository_against_real_database_host` runs the same
`factory::wake` via native mock imports against real SQLite, not canned replies.
Both tests assert read-derived outbox payloads, exact mixed DB/log call order,
committed SQL rows, whole-unit rollback after a duplicate semantic event,
durable reopen/continuation, and offline guest replay with the DB file deleted.
Operator approval/restore verifiers are explicit test fixtures. Application rows
and relations are host-provisioned test setup; this is not a deployment service.
The build is cached per test binary in `target/factory-unknown`.

`database_service` separately exercises real/mock marker-present/absent recovery
without guest execution, inaccessible-DB holds, exact WAL publication and
recorded-result replay with missing/extra/changed-call and poison controls.
Both adapters now also exercise WAL-safe backup, isolated restore, missing
reference refusal and actual recorded-result guest replay. Exact Factory records
roundtrip through 0.2 archives. The full eight-case frozen wire corpus passes
locally on both adapters; see the detailed
[requirement matrix](../../crates/coglet-runtime/DATABASE_QUALIFICATION.md).
This is not a hosted exact-head CI or final milestone acceptance claim.

## Supplemental guest transport checks

```sh
bash coglets/factory/check.sh
```

This existing script runs SDK/native repository tests and lint, then builds a
bounded `wasm32-wasip1` reactor for a **test-only Python Wasmtime/SQLite
transport**. That path remains supplemental: it does not qualify production
WASI admission, authorization, recovery or dispatch. The runtime test above
instead uses a no-WASI guest without widening any engine import allowlist.

The script additionally invokes `crates/coglet-runtime/tools/check-database.py`:
real/mock native runtime, DB recovery/backup and all frozen wire cases. The
existing required Rust job already invokes this owned script. Its historical
workflow step label still says supplemental; no workflow file was edited here.

## Remaining milestone D gates

- Run the wired qualification checks on the eventual PR's exact head in hosted CI.
- Obtain independent exact-head approval, green required CI and merge the one D
  PR. No ADR-0013 gate is waived. External dispatch remains Factory Phase 2.
