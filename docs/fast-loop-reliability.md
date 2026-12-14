# Fast Loop execution reliability

These helpers port product-neutral reliability ideas, not Minecraft actions or
transport authority. They are opt-in and leave the frozen ABI unchanged.

## Live mission board

`coglets/fast-loop-work/src/mission.rs` accepts tasks with an optional
`requirement` and `guards` list. A requirement is data:

```json
{"predicate":"at_least","pointer":"/stock","value":5}
```

`equals` compares a JSON pointer with an exact value. A guard has a `when`
requirement; when true it interrupts before another task enters. The board
rechecks every requirement against authenticated Fast Loop state on dispatch,
including after interrupt/resume. Missing state waits rather than guessing.
Legacy tasks without requirements retain verified-step semantics.

The private routing driver forwards world observations, acquisition state and
verified result state only for opted-in boards. The Slow Loop still cannot emit
body actions. A Running task cannot be declared finished from an observation:
it must receive the existing verified/not-entered/physical-cancellation result.
Guard cancellation of a fully declarative board resumes only after the physical
fence, with a fresh lease and state evaluation. Mixed legacy boards still need
explicit reconciliation. Verified-step counters restart only after cancellation;
leases continue increasing. Terminal missions remain terminal.

## Lossless interrupt cursor

`sdk/fast-loop/src/inbox.rs` exposes `InterruptCursor::since_seq` and
`wait_for_task_or_interrupt`. Here sinceSeq means the exclusive global inbox
index, NOT `Event.seq` (which is per source). `None` is before index zero.
The immutable inbox is the history; no bounded ring evicts unseen events.

The runtime already wakes the guest on inbox delivery. The cooperative wait
returns `Running` plus interrupting indices immediately for classified urgent
user/world events, even if completion is simultaneous; otherwise it returns
`Waiting` or `Completed`. All events, including nonurgent and foreign events,
are returned. The caller authenticates urgency and persists the returned `next`
cursor atomically with handling/effects. Reading alone never acknowledges rows.
An invalid/truncated announced range returns an error without cursor advancement.

## Reconnecting controllers

`ControlFence::apply` accepts the values of `X-Coworld-Generation` and
`Operation-ID`. Generations are canonical nonzero decimal u64s. Stale requests
and conflicting ID reuse map through `Refusal::http_status` to HTTP 409;
malformed headers map to 400 and a full lifetime receipt ledger maps to 429.

Required invariant: authenticate the controller, bind one fence per controlled
resource, and commit staged effects and the receipt under the existing writer
transaction. The closure stages only rollback-safe effects, never external I/O.
Persist the fence; never discard old receipts or reset it on reconnect. An
identical retry under a newer generation returns the original receipt without
re-entering; stale generations are rejected even for a cached ID. Operation IDs
are resource-wide across generations.

Coglet is not an HTTP server: no new network port is introduced. Its private
`slow.intent` application path accepts `generation` and `operation_id`, retains
receipts in the mission checkpoint and maps stale requests to
`HostError::Conflict`. Once opted in, unfenced planner intents are refused.
Transport adapters can map Conflict to 409 and pass the header values through.
Generation fencing is not authorization and does not replace physical leases.

## Vision context

`prompt::prune_old_tool_images` keeps the last N tool vision blocks in chronological
messages (`image`, `image_url`, `input_image`, and nested `tool_result` content).
It preserves tool IDs, text, result envelopes and non-tool user images. Zero
removes all tool frames. `StablePrompt::build_with_tool_images` applies this to
the bounded tool transcript in `PromptTail.events`; ordinary `build` remains
byte-compatible. Prune the provider copy, not the retained recording.

## Verification

- `cargo test --locked -p coglet-fast-loop`: image pruning, global cursor replay,
  interrupt/completion races, corruption refusal, generation/reconnect receipts.
- `cargo test --locked --manifest-path coglets/fast-loop-work/Cargo.toml`:
  `live_board_waits_for_fresh_state_after_interrupt_and_reopens_requirements`,
  `reconnect_generation_fences_intents_and_operation_id_deduplicates`, existing
  physical routing/cancellation and exact-once evidence tests.
