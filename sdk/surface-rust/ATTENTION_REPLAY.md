# Recorded attention inspection

Run from the repository root:

```sh
cargo run --locked -p coglet-surface-rust --example attention_replay -- sdk/surface-rust/examples/fixtures/attention_replay.json
cargo test --locked -p coglet-surface-rust --test attention_replay_command
```

`attention_replay` reads one explicit local JSON recording and applies it to the
existing `coglet_surface_rust::attention_context::Attention`. It prints one JSON
object with a `checkpoints` array, in operation order. It does not generate notes,
persist evictions, call providers, dispatch work, or schedule anything. This is
an offline inspector, not a production planning consumer or completion of the
broader [two-timescale attention idea](../../docs/ideas/two-timescale-attention-context.md).

## Recording

The shipped fixture demonstrates a full note tier, a pending replacement, and a
new event arriving while a note is in flight. All fields are required. No unknown
or duplicate keys are allowed, including inside operation payloads. There are no
nullable or defaulted input fields: `null`, missing, and a literal string `"null"`
are not interchangeable. All integers must fit their unsigned Rust field type;
floats, negative numbers and overflow are rejected.

Top-level fields:

- `limits`: `recent_us`, `recent_bytes`, `recent_tokens`, `recent_max`,
  `notes_max`, `note_bytes`, `note_tokens`, as defined by the existing SDK.
- `system`, `presence`: fragments `{ "text": "...", "tokens": 1 }`.
- `operations`: an array of `{ "logical_us": 0, "input": { ... } }`.

Each `input` is exactly one of these externally tagged objects:

```json
{"event":{"fragment":{"text":"heard\n","tokens":1},"completed":true}}
{"complete":{"seq":1}}
{"presence":{"fragment":{"text":"present\n","tokens":1}}}
{"begin":{}}
{"note":{"generation":1,"fragment":{"text":"goal\n","tokens":1}}}
{"acknowledge":{"evicted_generation":1,"replacement_generation":2,"persisted":true}}
{"prompt":{}}
```

`logical_us` is caller-supplied, monotonic (equal times are allowed), and has no
wall-clock meaning. The SDK enforces TTL, fragment limits, tier budgets, sequence
and generation validity. Token charges are supplied accounting, not tokenizer
estimates. JSON escape spelling is not retained, but decoded fragment UTF-8
bytes (including whitespace, CRLF, Unicode, NUL) are preserved without trimming,
normalization, or inserted separators.

Only successful recordings are accepted. An invalid operation, failed recorded
persistence acknowledgment, stale generation or backwards clock rejects the
whole recording. To inspect pending work, stop before the acknowledgment. An
acknowledgment merely replays an attestation: it neither performs nor verifies
persistence. It must name both exact recorded generations and `persisted:true`.
The actual external writer remains responsible for binding its write to the
exact eviction note; this tool never opens an output file.

## Output and bounds

Each checkpoint contains `index` (zero-based), `logical_us`, `result` (the SDK
operation output), `prompt` (`text`, `tokens`), `recent_sequences`, `notes`,
`pending`, and `eviction`. Note objects include `generation`, `first`, `through`
and `fragment`. `pending` and `eviction` are explicit JSON null when absent, not
omitted. A `begin` result includes the SDK's completed-prefix snapshot. Every
checkpoint also shows the assembled prompt at the last accepted logical time.

The input must be a trusted local regular file, at most 4 MiB, not a concurrently
replaced path or streaming source. The decoder retains serde_json's finite
recursion limit. At most 8,192 operations and 16 MiB of serialized output are
accepted. SDK limits remain stricter for fragments and state tiers. Output is
buffered with a hard size cap and written only after every operation succeeds.
Schema/state/budget/read failures produce nonzero exit status, empty stdout and
a fixed diagnostic without paths or private payloads. A downstream stdout I/O
failure cannot retract bytes already delivered; it is reported as a write error.

The tool never changes input files. Successful stdout intentionally contains
recorded private fragments; send it only to a destination you trust. It does not
read credentials or discover other files. No hidden clock, randomness, model,
network, journal, or persistence backend participates in replay.
