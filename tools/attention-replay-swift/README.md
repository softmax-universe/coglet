# Recorded attention-context replay

An offline inspector over the existing `CogletSurface.AttentionContext`. It
consumes caller-recorded logical-time operations, including supplied note text
and explicit persistence acknowledgments. It does not generate summaries, write
memory, plan compaction, maintain a narrator diary, dispatch work, call providers,
read credentials, or sample a clock. It implements only replay inspection from
[the broader attention-context idea](../../docs/ideas/two-timescale-attention-context.md).

From the repository root (Swift 6+):

```sh
swift test --package-path tools/attention-replay-swift
swift run --package-path tools/attention-replay-swift attention-replay \
  < tools/attention-replay-swift/Fixtures/late-note.json
```

The command takes no arguments and reads one UTF-8 JSON document from stdin.
The local package depends on `../../sdk/surface-swift`; no SDK manifest changes
or copied attention algorithm are involved. All operation semantics, limits,
TTL expiration and acknowledgment checks come from that SDK.

## Input

Every object must have exactly the documented fields. Duplicate keys (including
escaped aliases), unknown fields, nulls, floats, negative integers, invalid UTF-8,
and trailing content are refused. Integers must be JSON decimal UInt64 values,
not strings; counters/charges remain exact through UInt64.max. SDK limits and
fragment validation further constrain accepted values. Text includes its own
separators and token charges are caller-recorded, not tokenizer estimates.

The top-level fields are `system` and `presence` fragments (`text`, `tokens`),
`limits` with all seven SDK fields (`recentMicroseconds`, `recentBytes`,
`recentTokens`, `recentMax`, `notesMax`, `noteBytes`, `noteTokens`), and
`operations`, an array of:

| op | required fields in addition to `op` |
| --- | --- |
| `event` | `at`, `fragment` (`text`, `tokens`), `completed` boolean |
| `begin` | `at` |
| `note` | `at`, `generation`, `fragment` |
| `acknowledge` | `at`, `evictedGeneration`, `replacementGeneration` |
| `prompt` | `at` |

`at` is nondecreasing caller logical time in microseconds. `begin` captures the
completed recent prefix; its `generation` must be supplied by a later `note`.
A late note only replaces its captured sequence range, preserving newer events.
When a note would evict the oldest note, that old note remains until a recorded
matching `acknowledge`. Such a record asserts that persistence already succeeded;
this tool performs no persistence and cannot verify that external assertion.

## Output and finite bounds

Successful stdout is deterministic JSON Lines, one result per operation and a
`final` checkpoint (including for an empty operations array). Each row has
zero-based `index`, `at`, and SDK result `kind`. Events include `sequence`;
`noted` includes `generation`; `summarize` includes captured `generation`,
`first`, `through`, and exact `prompt` (`text`, `tokens`). A pending replacement
is shown as `eviction` (`oldest` and `replacement`, each with generation, range,
and fragment). Explicit `prompt` and `final` rows include the exact prompt,
`recentSequences`, retained `notes`, and pending `eviction` if any. Other absent
fields are omitted. JSON escaping is transport encoding: decoding `prompt.text`
recovers the exact SDK UTF-8 bytes, without added separators or normalization.
A final checkpoint inspects the last accepted time and does not advance TTL.

Hard command bounds are 4 MiB input, 20,000 operations/array entries, eight
nested containers below the root, 250,000 parsed values, and 16 MiB total output
(including line separators). SDK bounds additionally cap fragments, recent
windows, retained notes and the single pending replacement. Inputs or outputs
exceeding any bound are refused, not truncated. Buffering stays finite and output
is published only after the complete document parses and all operations succeed.

Any refusal exits nonzero with empty stdout and only
`attention-replay: refused` on stderr. No private text, JSON decoder errors or
partial successful checkpoints are printed on failure. The tool never modifies
its input. As with any stdout writer, delivery errors or process termination
are not transactional filesystem publication; callers needing a durable artifact
should capture stdout to a private temporary file and rename on success.

The five named subprocess tests cover delayed notes, pending eviction, a
7,200-second replay, atomic refusal and exact prompt bytes. They execute the
built command, not a reimplementation of its algorithm.
