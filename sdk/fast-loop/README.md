# coglet-fast-loop

Reusable guest-SDK pieces for a low-latency control loop with asynchronous
planning (docs/plan.md, Phase 4 "fast loop"). The Mindister avatar and the Baby
Bear conversation route plug a `Controller` into `FastLoop`; the loop owns the
bounded-compute and async-plan mechanics.

- **Fast path, every observation.** `Controller::decide` runs locally against a
  deterministic work `Budget` (units the controller charges itself; the loop cannot
  verify the controller charges honestly). If a charge
  is refused the loop emits the controller's O(1) `fallback` instead and counts
  the tick as degraded. The tick itself makes no LLM call and never waits. A step
  that carries a new `runtime.inbox` wake reads and validates announced rows with
  bounded 64 KiB range reads (1 MiB per row, not lifetime history, and not charged
  to `Budget`), then ticks; steps without a new wake never open it.
- **Slow path, asynchronous.** With nothing pending, `wants_plan` stages one
  `llm.complete` request. The reply arrives in a later step as a `runtime.inbox`
  wake over `/data/inbox.jsonl`; only the awaited request id from the configured
  sender is accepted, then `parse_plan` validates it. Failure, rejection, timeout
  and a host-refused request back off and never cost a tick its action. Late,
  duplicate, foreign and unrelated inbox messages are counted and ignored.
- **Lifecycle custody.** Optional, default no-op `Controller::plan_request_outcome`
  receives the exact observation after every host attempt (`Some(request_id)` for
  acceptance, `None` for refusal). `Controller::plan_terminal_outcome` receives the
  original pending ID before removal and a `PlanTerminalOutcome`: `Succeeded(&plan)`,
  `Rejected`, `Failed`, or `TimedOut`. Callbacks run at each transition, including
  multiple transitions in one wake; ignored or invalid replies emit none. These
  are source-only hooks, not new state fields or wire messages. As with the other
  controller methods, callback implementations must be deterministic.
- **State.** One JSON file under `/data` (tick, plan, pending request, inbox
  cursor, stats; serialized in field declaration order). Replay of the recorded batches and inbox bytes reproduces every
  effect and every state byte. Inbox lines are validated against the ABI schemas
  (canonical sorted-key compact JSON, LF-terminated, no CR; `inbox-message`; for
  `llm.reply`, `action.outcome` and `runtime.action_rejected` their payload schemas;
  index equals position; sender equals the event source; outcome correlation ids
  agree) for every line up to the woken index before any is applied; later lines are
  not read. Not checked: message-id uniqueness across lines. The message `id` is the
  runtime's and is not compared with the event correlation_id. Numbers go through
  explicit JSON/profile-value conversion, so a build that enables serde_json
  `arbitrary_precision` behaves the same. A damaged, oversized or unreadable inbox is
  counted (`inbox_faults`); unread rows and the byte/index checkpoint are retained
  for retry while routed observations continue. The state stores `inbox_offset`
  after successful validation/application. Legacy index-only states migrate once
  with a streaming scan that does not retain acknowledged bodies. ABI 1.0 inbox
  bytes remain append-only; lifetime disk/trace retention is unchanged.

The budget is a work count, not wall time. It sits inside the runtime's manifest
`compute` / `wall_time_us` limits, which stay the hard bound on any step.

## Stable planning prompts and optional prefix lint

`prompt::StablePrompt::build(&PromptTail)` produces the gateway's existing
`system` / `user` string input shape. Return that map from `plan_request`:

- System JSON, in fixed field order: standing identity, instructions, ordered kit,
  fixed reply schema. Kit order is preserved; do not derive it from an unordered
  collection or flip it per tick. Use the same reply schema for a controller kind.
- User JSON: observations, events, goals, running program. All volatile context
  belongs here. The helper consults no clocks, random IDs or ambient state.

Callers must bound their inputs and still validate parsed replies against the
current kit. The helper does not grant verbs or enforce a schema on model output.
Existing controllers remain unchanged; adoption of the builder is explicit.

`FastLoop::new(controller, config).with_prompt_prefix_lint()` separately opts into
a diagnostic (off by default). It hashes the exact UTF-8 bytes of a string
`input.system`, not the request envelope or the user tail. Only host-accepted
requests advance the persisted `prompt_prefix_sha256` baseline. The first sets
it silently; a changed accepted prefix attempts one fixed warning containing only
the old and new SHA-256 digests. No prompt content, tool names or request IDs are
logged. Missing/non-string system values are ignored. Log refusal is ignored after
pending custody is established and is never retried; neither it nor an LLM refusal
stops fast actions. Disablement leaves an existing baseline untouched; re-enabling
compares to that last fingerprinted accepted request.

The optional state field has a serde default and is omitted when absent, so legacy
state and fresh default-disabled serialization retain their bytes. Replay must
use the same controller configuration and host acceptance/refusal outcomes.
This implements only the prompt-layout slice of idea #381: no scheduling,
compaction, measured cache-hit or provider-latency claims.

`cargo test --locked -p coglet-fast-loop --test prompt_prefix` covers stable system
bytes with volatile tails, ordered kit changes, one digest-only warning, refused
attempts, reconstruction/replay, legacy/default bytes and log-refusal custody.
The harness records SDK calls; it is not a native runtime or a paid model test.

## Standing-rule prompts

`WatchesLoop` preserves exactly `{system, user}` string inputs (including every
system byte) or a single `{prompt}` string. Other controller maps are serialized
deterministically into a single prompt. Wake reason and law descriptions are
appended only to user/prompt text, never as extra outer keys. Appended context is
at most 8 KiB (16 laws, 8 action names each; condition traversal 32 nodes/8 depth,
1 KiB per condition and 128 bytes per label). Programs and action/kernel arguments
are omitted. These descriptions grant no authority; journal reasons, pinned-rule
restrictions, retries and installed action validation remain unchanged.

`cargo test --locked -p coglet-fast-loop --test watches_laws`

- `watch_split_prompt_preserves_system_and_exact_two_key_shape`
- `watch_legacy_input_becomes_single_prompt_string`
- `law_summaries_describe_condition_and_action_without_program_or_args`
- `watch_reason_remains_journaled_after_prompt_normalization`
- `normalized_watch_prompt_replays_to_same_files_effects_and_digest`

## Named tests

`cargo test --locked -p coglet-fast-loop --test fast_loop`

- `avatar_meets_tick_budget_while_planning_continues_asynchronously`: on the
  fixture map (`tests/fast_loop.rs`, a wall between start and goal) with a mock
  LLM that answers 12 ticks late: the goal is reached, no tick charged more than the
  stated 64 work units, no step exceeded the stated 50 ms host-measured wall budget
  (debug build; typical steps are far below), the plan landed exactly 12 steps
  after the request, and the avatar acted on ticks while the request was in flight.
- `reflex_alone_stalls_at_the_wall_and_the_async_plan_is_what_gets_around_it`:
  negative control. With the host refusing LLM requests the avatar stalls at the
  wall; with a 40-tick planner it arrives.
- `replay_reexecutes_each_step_without_llm_or_world_and_matches_every_effect_and_state`:
  fresh instance, recorded inputs only (no world, no LLM): effects and file hashes
  match at every step; a tampered reply and a changed seed are detected.
- `exhausted_budget_degrades_to_the_fallback_and_never_overruns`
- `failed_foreign_duplicate_and_malformed_replies_never_stall_ticks`
- `unanswered_request_times_out_and_its_late_reply_is_ignored`
- `refused_request_costs_neither_the_action_nor_the_tick`
- `plan_expires_after_ttl_and_a_finished_plan_is_dropped`
- `lines_after_the_woken_index_are_neither_validated_nor_applied`
- `budget_charge_refuses_without_overflow_or_partial_charge`
- `valid_reply_with_runtime_allocated_id_is_applied`
- `provider_failure_and_timeout_back_off_exactly_backoff_ticks`
- `extreme_counters_and_config_saturate_instead_of_wrapping_or_panicking`
- `damaged_inbox_is_counted_and_never_stops_the_fast_path` (missing line, CRLF, non-canonical spacing, malformed or mismatched action.outcome, no
  final LF, index gap, sender/source mismatch, schema-invalid reply, oversize)
- `inbox_is_not_read_unless_a_wake_names_a_new_line`
- `action_deadline_overflow_is_refused_not_wrapped`
- `zero_backoff_retries_a_refused_request_on_the_next_tick_and_nonzero_waits`
- `bad_observations_are_counted_and_skipped_without_effects`

## Limits

The harness is a transactional test host and a mock LLM, not the native runtime or
a WAMR engine, and replay means re-executing the guest against recorded inputs. The
fixture controller and map are test code; this crate does not ship a game policy.
Builds for `wasm32-wasip1` (checked locally, not yet a CI step; a product guest crate
should build its own guest). The 50 ms wall bound times the in-memory test host only,
so it is a coarse regression guard on shared CI hardware, not a latency claim for a
device. Mindister's avatar adoption and the Baby Bear conversation route are
separate cards.
