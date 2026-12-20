# Offline think-queue replay

Run from the repository root:

```sh
cargo run --locked -p coglet-llm --example think_queue_replay -- crates/coglet-llm/tests/fixtures/think_queue_replay.json
cargo test --locked -p coglet-llm --test think_queue_replay_cli
```

This example consumes caller-owned JSON recordings using the real
[`ThinkQueue`](../src/think_queue.rs). It does not call a provider, read a clock,
start a gateway, sleep, dispatch actions, or change production scheduling. Slots
in a recording are offline simulation inputs, not a claim of production
multi-slot support. It measures queue waits, not prefix-cache hits or GPU speed.

## Input version 1

The root has exactly `version` (integer 1), `config`, and `records`.
[`think_queue_replay.json`](../tests/fixtures/think_queue_replay.json) is a complete
working example. All config fields are required:

- `max_queue`: positive integer, at most 65,536 waiting requests.
- `routes`: object mapping route names to positive slot counts (1..1,024).
  There must be 1..256 routes; names are 1..256 bytes without control characters.
- `batch_wait_ms`: unsigned integer milliseconds.
- `epsilon`, `recency_floor`: finite numbers in [0,1].
- `rethink_interval_ms`: unsigned integer, at least 2.

`records` contains 1..4,096 entries. Every record has unsigned integer `at_ms`
and string `op`. Timestamps must be nondecreasing, including equal-time records
in their original array order. Every field listed below is required; unknown
fields and unknown operations are refused.

| op | Additional fields | Meaning |
| --- | --- | --- |
| `submit` | `id`, `coglet`, `route`, `score`, `rank`, `why` | Call SDK submit. |
| `poll` | none | Call SDK poll once; retain all returned starts. |
| `complete` | `id` | Complete the actual ticket emitted for this local request. |
| `cancel` | `id` | Cancel this active queued or running request by coglet. |

`id` is a recording-local string (1..256 bytes, no control characters), unique
across the entire recording, even after completion, cancellation or dropping.
It is not an SDK ticket or a coglet ID. A coglet may be resubmitted under a new
local ID after its earlier request terminates. `coglet` follows the same string
bounds. `route` must be configured. `score` is finite in [0,1], `rank` is an
unsigned integer, and `why` is 1..64 bytes without control characters.

Only successful queued admissions establish active IDs. A poll maps every
returned SDK `Start.ticket` to its submission's local ID. Completion requires
that exact active started ID: unknown, dropped, not-yet-started, cancelled,
repeated, or stale IDs fail the entire replay. Cancellation accepts queued or
running IDs, releases their mappings, and does not update recency. Invalid
requests, duplicate coglets and queue-full errors also fail the entire replay;
a below-epsilon admission is a normal reported drop, not an error.

There are no implicit polls at record timestamps, completion times, or reported
next-wakes. Record a `poll` when the caller actually polled. Completion can free
a slot while other work is decoding; polls before the batch deadline emit no
starts. Idle routes can start a wave immediately on the next recorded poll.
Open requests at end-of-recording remain queued/running in the report; nothing
is invented to drain them. SDK policy determines scores at admission and again
at poll, ordering within each route, and lexicographic route traversal.

## Output and limits

One compact deterministic JSON object plus newline is written to stdout only
after all records succeed. Keys are emitted in deterministic order; event arrays
preserve input order and starts preserve SDK order. There are no generated
wall-clock values or random IDs. Each event contains:

- its zero-based `index`, `at_ms`, `op`, and operation result;
- submissions: `id`, actual `admission`, and `effective_score`;
- polls: `starts` containing local `id`, actual SDK `ticket`, `coglet`, `route`,
  original/effective score, `why`, `waited_ms`, and start `reason`
  (`idle` or `batch_wait`);
- completions: `id` and actual `ticket`; cancellations: `id` and SDK
  `cancelled` classification (`queued` or `running`);
- actual `next_wake_ms` (nullable) and SDK `counters` after the operation.

Top-level `counters` are the final SDK snapshot. `wait_quantiles` are the SDK's
lexicographically ordered `(route, why)` groups, not groups by start reason.
Each contains retained `samples`, nearest-rank `p50_ms`, and `p99_ms`. The first
128 distinct groups are retained, each with its latest 256 starts; report
`wait_telemetry.dropped_keys` and `evicted_samples` expose overflow without
merging unrelated reasons. Only emitted starts feed this telemetry.

Input must be a local regular file of at most 1,048,576 bytes. The read itself
is capped, even if the file grows. No stdin, directory traversal, output file,
network endpoint, or provider option is supported. SDK config/request bounds
and the 4,096-record ceiling also bound active-ID maps, total emitted starts,
and buffered report memory. JSON parsing uses serde_json's default nesting
limit. Paths are trusted caller-owned files, not a hostile filesystem sandbox.

Malformed JSON/schema, regressed timestamps, invalid configuration, excess
bytes/records, or any SDK refusal exits nonzero with a diagnostic on stderr and
empty stdout. Successful serialization is buffered before output; an OS write
failure can still interrupt stdout, so consumers must check the exit status.
This is local example/report format, not a frozen wire protocol or journal.
