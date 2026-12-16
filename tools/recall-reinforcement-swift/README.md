# Offline recall reinforcement replay

Run from the repository root with Swift 6.0 or newer:

```sh
swift run --package-path tools/recall-reinforcement-swift RecallReplay < recording.json > result.json
swift test --package-path tools/recall-reinforcement-swift
swift test --package-path sdk/surface-swift
```

This standalone package consumes the existing local `CogletSurface` product.
It calls the shipped `RecallReinforcement` and `RecallSelection` APIs; it does
not copy their source or math, alter shared manifests, or edit native apps.
See [SDK reinforcement](../../sdk/surface-swift/RecallReinforcement.md) and
[idea #382](../../docs/ideas/memory-recall-and-forgetting.md). This command covers
explicit reinforcement only, not all acceptance criteria of that idea.

## Caller recording (version 1)

All fields shown are required. No unknown fields, duplicate keys (including
escaped spellings), nulls, fractional/exponent/negative numbers, or coercions are
accepted. Integers are exact unsigned decimal UInt64 values; weight and
forgetfulness must also fit UInt32 and the SDK's narrower semantic bounds.

Save this as `recording.json` to reproduce the ten-day vector:

```json
{
  "version": 1,
  "batch": {"records": [], "logicalTimeMS": 0},
  "operations": [
    {
      "op": "initialize", "nowMS": 0,
      "id": "episode", "text": "plan offline", "tags": [],
      "kind": "episode", "weightPermille": 1000, "pinned": false
    },
    {
      "op": "select", "nowMS": 864000000,
      "text": "plan", "tags": [], "seed": 0, "limit": 8,
      "forgetfulnessPermille": 1000
    },
    {
      "op": "touch", "nowMS": 864000000,
      "ids": ["episode"], "forgetfulnessPermille": 1000
    }
  ]
}
```

The selected ID has `chancePPM: 546711`; the touched episode has
`stabilityMS: 673862544`, `uses: 1`, and `lastUsedMS: 864000000`.
Use kind `fact` for four-day initial stability, or `episode` for one day.
Weight scales initialization via the SDK. Pinning prevents fading/growth, not
explicit last-use/use-count updates or relevance requirements.

For subsequent recordings, supply the complete returned `batch` as the next
input batch, including `logicalTimeMS`. Each record has exactly these fields:

```json
{
  "id": "episode", "text": "plan offline", "tags": [],
  "kind": "episode", "weightPermille": 1000, "pinned": false,
  "createdMS": 0, "lastUsedMS": 864000000,
  "stabilityMS": 673862544, "uses": 1
}
```

## Three separate operations

- `initialize` appends one record; creation does not count as use.
- `select` returns read-only hits (`id`, `score`, `chancePPM`). It never changes
  the batch, including its logical clock. Multiple selections are allowed.
- `touch` explicitly chooses a subset of IDs from the most recent selection in
  this recording. It does not infer that a hit was used. Unknown, unselected,
  or duplicate touch IDs refuse the entire recording. An initialization or a
  successful touch invalidates that selection; select again before touching
  again. An empty chosen subset is allowed and advances the retained clock.

All operation times must be nondecreasing from the input batch's retained
clock, including read-only selections. Record times must satisfy
`createdMS <= lastUsedMS <= logicalTimeMS`. There is no ambient notion of
“future”: future state means a record timestamp beyond that caller-retained
clock. The command never reads wall time. Selection-only transactions retain
the original batch clock; their observation time is not a state mutation.

## Atomic output and limits

On success stdout is one deterministic, sorted-key JSON object plus a newline:
`{"batch": ..., "selections": [{"operationIndex": 1, "hits": [...]}]}`.
Order of records and operations is retained. On refusal the exit status is 1,
stdout is empty, and stderr contains a short diagnostic without caller text.
The entire recording is evaluated before any output. Even zero operations
validate the entire supplied state, including unused/pinned records.

The command reads stdin only and writes stdout/stderr only. It does not open
or mutate caller state files. The caller must check exit success and then
persist the complete new batch transactionally; do not redirect stdout over
the input. Re-executing an identical recording produces identical bytes, but
applying an already committed touch again is not idempotent. Persistence,
concurrent-writer coordination, authorization and transaction identity remain
caller responsibilities.

Bounds: 8 MiB input, maximum container depth 12, 2048 elements per JSON array,
256 operations, 2048 records/touch IDs, 8 hits per selection. SDK limits also
apply: nonempty control-free IDs up to 128 UTF-8 bytes, nonempty text up to
2048 bytes, query text up to 4096 bytes, up to eight tags of 128 bytes and eight
distinct normalized tag terms, weight 1–100000, forgetfulness 0–1000000,
and positive stability up to ten memory-years. UInt64 counters/time may reach
UInt64.max; SDK saturation semantics are retained, never numeric truncation.

Only pass caller-exported, already-authorized local data. Text and tags are
opaque, never instructions or authority. There is no network, provider,
authority lookup, ambient clock, automatic use, forgetting sweep, rendering,
embedding acquisition, or app/runtime integration. This versioned local tool
profile is not a frozen protocol/ABI.

## Subprocess acceptance

`CommandTests` exercises the actual executable for episode/fact initialization,
ten-day selection/growth, no-touch selection, explicit selected-ID touch,
pinned/unused records, deterministic byte replay, retained batches, duplicate
and unknown IDs, future/regressed timestamps, exact integer extremes,
duplicate/unknown JSON keys, type/byte/depth/count bounds and atomic refusal.
Every subprocess also verifies its input file is byte-for-byte unchanged.
