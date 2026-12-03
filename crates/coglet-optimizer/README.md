# coglet-optimizer

Slice 3 of the [Loopy mechanism design](https://github.com/softmax-universe/coglet/pull/321).
This is a host-side decision library, not a running coglet or a new wire protocol.
It depends on `coglet-llm`, never the router kernel or engine crates, calls no
models itself, and cannot install policies. The Optimizer retains ticket/patch
ownership; Gate admission and the manage-port executor remain separate.

## Detector → scanner

Feed committed `stall::StepSeen` summaries to `StallDetector::observe`. Goal IDs
are host-assigned `u64`s. An observation returns `Option<Stall>`; constructing a
`scanner::Slice` requires that typed stall. Feed newest-first trace summaries to
`Slice::new`, then call `Scanner::scan`. Slice retains at most 60 steps and 32 KiB
of **serialized JSON including escapes and metadata**. An oversized next step
ends the slice without retaining it. At most 60 input items are consumed, even
from an infinite iterator. Keep privacy/access scope filtering in the trace
producer; these compact summaries are not authority to retrieve private traces.

`StallThresholds` defines five checks. Zero disables an individual scalar check;
`None` disables k-of-n. Recurrence means occurrences in the newest 256 goal steps,
not a consecutive run. k-of-n can fire as soon as k failures exist, even before n
steps have arrived. Verification and progress reset only their own consecutive
counters; progress does not erase recurrence evidence. Reason precedence is
same-situation, same-pair, consecutive-unverified, k-of-n, no-progress. Alarms do
not erase evidence. Goals are deterministic LRU (front evicted on the thirteenth
active goal); each observation touches its goal. A cooldown suppresses exactly
the next clamped `[20, 2000]` observations **for that goal**, while retaining and
updating evidence. Threshold changes preserve existing evidence.

`RuleScanner` is a deterministic baseline. A later LLM-backed `Scanner` must pass
its raw response through `parse_verdict`: bounded JSON, strict tagged-object
schema, no unknown/duplicate fields, bounded nonempty brief/reason, validated
thresholds (not all disabled), clamped cooldown. Accepted JSON examples:

```json
{"kind":"change_policy","brief":"Inspect the repeated failing action"}
{"kind":"cooldown","steps":40}
{"kind":"nothing"}
{"kind":"escalate","reason":"Verification keeps failing"}
```

`change_thresholds` uses a `thresholds` object with the five `StallThresholds`
fields; `not_verified_of_newest` is either null or `{"k":20,"n":40}`.

## Wave B integration: one turn scheduler

Create one `orchestrator::Orchestrator::new(coglet_account, optional_window_cap)`
per optimizer/account. All Factory/Optimizer turn producers call the same instance:

- `Request { asker, urgency, about, brief, estimated_cost }`
- `Asker::{Scanner, Metacognition, EpisodeEnd, Review, Sleep, Operator, Gate}`
- `Urgency::{Deferred, StalledNow}`
- `ask(request, logical_now_ms, &ledger) -> Result<Ruling, String>`
- `Ruling::{Start(Turn), Covered, Merged, Preempted { previous, next }, CapReached}`
- `complete(turn_id, logical_now_ms, &ledger)` drains waiting work, with stale
  completion fencing; `resume(logical_now_ms, &ledger)` retries capped pending
  work after there is no running turn.

Slice 4 should submit `Asker::Metacognition`; Slice 5's bounded asks submit
`Asker::Sleep`. `about` is the stable semantic dedupe key **within this account**;
use a goal/episode/scope-qualified key when those differ. Duplicate running or
waiting keys are Covered, regardless of caller/urgency. Otherwise waiting briefs
are retained as separate typed requests and merged into one turn, stable-sorted
by urgency. Turn estimates sum all constituent requests (checked integer
arithmetic), and all of them re-enter ledger admission before launch. Only a
strictly higher urgency may replace work aged **less than** 60,000 ms; the old
briefs are carried forward. The caller must acknowledge cancellation before
executing the replacement. Completion of the old turn ID is rejected.

`SpendLedger` is read-only and implemented for the real SQLite `coglet_llm::Gateway`.
Each admission requires `budget - spent - reserved >= estimated_cost`, checked
with signed-range and overflow validation. Ledger errors leave scheduler state
unchanged. The optional logical-time window cap conservatively charges each
started turn's entire estimate, including replacements; no refunds on completion
or cancellation. Its fixed window begins on the first accepted scheduler action;
a new window starts once the injected elapsed duration reaches its limit.

**Execution contract:** estimates are hard upper bounds, not permission to spend
without gateway admission. A ledger read cannot atomically reserve money. The
host must enqueue actual LLM requests through Gateway's transactional reservation
boundary and enforce the turn ceiling, persist state, and serialize calls to this
one scheduler. No provider call or ticket dispatch is performed by this library.
Scanner/model execution, runtime trace wiring, Factory ticket submission, and
Gate-mediated policy application are integration follow-ups, not silently
installed behavior.

Both detector and scheduler implement validated Serde round trips for local
persistence/replay. They are implementation state, not frozen wire envelopes.
Queue/state counts, strings, estimates, goal history and cooldowns are checked
on restore; hosts should bound incoming snapshot bytes before deserialization.

## Metacognitive self-watch (`metacog`)

`SelfWatch::observe` records committed `StepSeen`s, keeping the newest 240. It
resets evidence, cadence, and strikes on a goal-ID change; restore rejects mixed
goal histories. Use stable goal IDs (do not reuse an ID for unrelated goals).
It returns `true` every `cadence_steps` steps (default 20), and the check stays due
until `judge` runs. Cadence is counted in steps so replays stay deterministic.
Wall-clock cadences belong to the host. The host shows `window()` (the newest 60
steps) to a judge and passes the claimed `Serving` to `judge`. Plain-code
counters can only make that claim more pessimistic:

- An empty window turns every claim into `CannotTell` (no unscoped review).
- Fewer than `min_progress` progress steps in the window turn `Serves` into
  `DoesNotServe`.
- `CannotTell` is neutral. `Serves` resets the strike count.

The third consecutive `DoesNotServe` returns `LookWider` with up to 240 steps and
resets the strike count. `LookWider::request` builds an urgent Orchestrator
`Request` deduplicated by `metacognition:look_wider:goal:<goal_id>`; the Orchestrator still
applies its spend cap. `parse_remedy` strictly parses the wider review into one
of `nothing`, `turn`, `rollback`, or `set_aside` with 1–4 distinct bounded rule
IDs. A remedy is a request, not authority. `remedy_request(remedy, goal_id, estimate)`
schedules a `turn` with the required goal ID in its dedupe key. Distinct goals
retain distinct briefs; repeat requests for the same goal remain deduplicated.
The host maps `rollback` to a `RollbackRequest` and `set_aside` to an
Optimizer-sealed `SetAsideStatements` envelope (Slice 6) for fast-loop
abstention (Slice 1). That wiring is the 4b follow-up.

## Tests

`tests/acceptance.rs` names the primary acceptance cases;
`tests/metacog.rs` covers progress override of optimistic `Serves`, the
three-strike `look_wider` escalation, and strict remedy parsing;
`tests/invariants.rs` adds reset/expiry, persistence, overflow, malformed JSON,
bounded-input, and scheduler failure-atomicity cases. The real SQLite ledger test
uses only Gateway public APIs to create reservations and settle actual spend;
no provider network or paid key is used.
