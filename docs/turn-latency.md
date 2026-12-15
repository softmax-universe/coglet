# Turn receipt and latency

The trusted host calls `Kernel::admit_turn(target, correlation_id, submitted)` at
user-input admission, before observation, memory, model work or prior-turn drain.
It returns and broadcasts a payload-free `turn.ack` (`state: thinking`, indicator
`💭`). This path takes no kernel State/database lock and performs no I/O. Subscribe
before admitting input. Receipt is not completion or permission to execute.

Authenticated `hub.events` admission also recognizes `speech.end` and emits the
same receipt after durable admission, before downstream observation. Unchanged
batch retries do not emit a second receipt. Remote authorization and durability
can take time; the no-I/O instant path is the explicit local admission API. Its
`submitted` instant must come from the same process. The remote handler samples
before its worker queue, so queue wait is not hidden from the measurement.

`subscribe_turn_events` is a bounded, nonblocking trusted-local broadcast intended
for UI/SSE hosts. Forward `turn.ack` immediately; do not wait for the periodic
console file. Milestone/stage updates publish `turn.latency` snapshots, and lagged
consumers recover with `turn_latency_snapshot(target)`. The host must apply its
existing target/export authorization before forwarding, including SSE reconnects.
No new frozen hub or adapter wire method is introduced. The opt-in console JSON
also exposes each selected target's `turn_latency` snapshot.

Snapshots retain the last 128 admissions (including incomplete turns), partition
before aggregation by target, and compute nearest-rank rolling p50/p95 with sample
counts. Missing observations are null and excluded, never invented zeros. First
observations win. Retention is process-local and resets on restart; this is not a
durable audit or billing ledger. Dedupe of explicit local admissions lasts only
while retained; authenticated remote batch dedupe remains durable.

Measurements:

- `submit_to_ack_ms`: local monotonic admission receipt.
- `submit_to_first_reply_ms`: first prepared speech reply (or explicit host mark).
- `submit_to_first_action_ms`: first prepared non-speech action (or host mark).
- `input_to_hud_ms`: client-measured input-to-render interval, supplied by the host;
  server clocks cannot measure pixels. Do not substitute receipt for render.
- `preflight_ms`: provider preparation/authorization/secret lookup after any prior
  turn drain, not queue/drain time.
- `llm_total_ms`: actual HTTP request through bounded body decode.
- `llm_ttft_ms`: explicit producer sample when a streaming backend supports it.
  The current nonstreaming HTTP adapter leaves this null: response headers are not
  a token, and total response time is not TTFT.
- `prompt_tokens`, `cached_tokens`: successful provider usage, collected through a
  host-only side channel without changing ABI reply or billing semantics. Absent
  cache usage stays null; explicit zero is retained. Existing unsupported cache
  billing refusals remain unchanged.
- `adapter_ms`: initial dispatch plus original-ID reconciliation elapsed time;
  an uncertain result is not a successful physical action.

The live gateway joins provider usage to admitted turns by request correlation ID.
Embedders using other providers call `turn_stages` and `turn_milestone` at their
actual producer boundaries. Reply and action can legitimately occur in either
order; both follow ack. A reply-then-action test asserts that observed sequence,
not an artificial constraint that forbids tool-first turns.

Regression commands:

    cargo test --locked -p coglet-runtime --lib trace::
    cargo test --locked -p coglet-hub --lib kernel::turn::tests

The hub regression exercises a real loopback HTTP backend delayed by 2000 ms,
provider-decoded prompt/cache usage, a held kernel State lock, instant receipt,
ordered reply/action samples and update snapshots. Another test drives authorized
speech admission, denied peers, private-text omission and durable batch retry.