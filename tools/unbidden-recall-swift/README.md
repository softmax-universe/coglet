# Unbidden recall preview/commit (offline Swift utility)

Build and exercise the real subprocess:

```sh
swift test --package-path tools/unbidden-recall-swift
swift run --package-path tools/unbidden-recall-swift UnbiddenRecallReplay < input.json > new-output.json
```

Use a private new output destination (shell `set -C` / noclobber can prevent
replacement). The program accepts no arguments and only reads stdin and writes
stdout/stderr. It does not open paths or persist anything. Shell redirection is
the caller's responsibility; an empty redirected file may exist on refusal.

This is caller-private plaintext, not authenticated state, an authorization
claim, production integration, automatic context injection, or completion of
[the memory idea](../../docs/ideas/memory-recall-and-forgetting.md). The caller
must already be authorized for every input record, keep a separate state per
caller/view, protect all input/output, and explicitly decide whether any returned
text belongs in context. Record text is opaque data, never an instruction.
There are no network/provider calls, credentials, ambient clocks, user-data
lookups, record mutations, embeddings, rendering, or forgetting sweeps.

## Exact input (version 1)

One UTF-8 JSON object, followed only by JSON whitespace. Every field shown below
is required; unknown/duplicate fields (including escaped duplicate names), null,
invalid UTF-8/escapes, trailing data, and wrong types are rejected. All numbers
are unsigned decimal integers without sign, leading zeros, fraction or exponent.
Times, seed, cooldown and stability fit UInt64; weight and forgetfulness fit
UInt32 and their SDK bounds. No optional/default input fields exist.

```json
{
  "version": 1,
  "records": [{
    "id": "r1", "text": "plan offline", "tags": [],
    "lastUsedMS": 0, "stabilityMS": 1,
    "weightPermille": 1000, "pinned": true
  }],
  "state": {"clockMS": 0, "stamps": []},
  "operations": [
    {"op": "preview", "cooldownMS": 10, "perception": {
      "text": "plan offline", "tags": [], "nowMS": 10,
      "seed": 0, "forgetfulnessPermille": 1000
    }},
    {"op": "commit"}
  ]
}
```

A stamp is exactly `{"id":"r1","lastUnbiddenMS":10}`.
Records are already-authorized SDK RecallRecords, not an authority database.
IDs have exact raw UTF-8 identity, without Unicode normalization. Canonically
equivalent but byte-distinct IDs remain distinct. The SDK checks duplicate IDs,
control characters, finite field bounds and logical-time consistency.

Operations:

- `preview` calls existing `UnbiddenRecall.select` with output limit fixed at one.
  It returns zero or one unchanged record, score/chance and proposed state. It
  replaces any pending proposal, but never changes retained state or a separate
  clock cursor. A later preview can use an earlier time than an uncommitted
  preview, provided it is not earlier than retained state or record times.
- `commit` adopts the latest successful preview's proposed state, including a
  successful no-hit proposal's clock. It consumes the pending proposal. Commit
  before preview or a second commit without a new preview refuses the entire
  recording. It cannot accept caller-forged proposals or choose an older preview.
- Retained state changes only on commit. Preview alone never injects context or
  advances retained stamps/clock. No operation edits the supplied records. An
  empty operation list validates records and state but returns state unchanged.
  Cross-record/state union capacity is checked by the SDK at each preview.

## Exact output

One sorted-key UTF-8 JSON object plus newline, deterministically identical for
identical accepted input. Key order is not meaningful to consumers. For the
example above (shown with layout for readability):

```json
{
  "version": 1,
  "state": {"clockMS": 10, "stamps": [{"id": "r1", "lastUnbiddenMS": 10}]},
  "previews": [{
    "operationIndex": 0,
    "hits": [{
      "record": {"id": "r1", "text": "plan offline", "tags": [],
        "lastUsedMS": 0, "stabilityMS": 1, "weightPermille": 1000, "pinned": true},
      "score": 2000, "chancePPM": 1000000
    }],
    "proposedState": {"clockMS": 10, "stamps": [{"id": "r1", "lastUnbiddenMS": 10}]}
  }]
}
```

`state` is the final retained state; `previews` has one entry per preview (not
per commit), indexed by zero-based input operation index. A no-hit entry has
`hits: []` and still has a proposed state. Output state can be supplied as the
next input's state; this is explicit caller retention, not replay protection or
provenance. Replaying an input always starts with its supplied state. Dropping
stamps resets cooldown, and this tool neither authenticates nor prevents that.

## Bounds and refusals

- Input: at most 8 MiB, read with a one-byte oversize probe before parsing or
  decoding. JSON nesting depth at most 12 and every array at most 2048 entries.
- At most 2048 records, 2048 retained stamps and 16 operations. SDK preview
  additionally requires the union of stamp/record IDs to fit 2048.
- SDK limits: IDs 1–128 UTF-8 bytes without controls, nonempty record text at
  most 2048 bytes, perception text at most 4096 bytes, at most 8 tags of at most
  128 bytes and 8 normalized tag terms, weight 1–100000, forgetfulness 0–1000000.
  All records, even irrelevant/suppressed ones, are validated.
- Output: at most 4 MiB including newline. The entire bounded result is encoded
  and checked before the first stdout write. Many maximum-size snapshots can
  exceed this cap and refuse even if each individual preview is SDK-valid.
- The existing SDK owns selection, ASCII lexical/tag scoring, seeded fading,
  score floor (inclusive 2000), raw UTF-8 tie ordering, cooldown equality/zero,
  stamp ordering, stamp union capacity and clock checks. No duplicate ranking or
  cooldown algorithm is implemented here. Pinning exempts fading, not relevance
  or cooldown. Stability zero is treated as one by the SDK.

Every input/SDK/encoding refusal exits 1, writes exactly
`UnbiddenRecallReplay: refused` plus newline to stderr, and writes no stdout.
Successful execution exits 0 with empty stderr. A later invalid operation
refuses the whole recording, with no partial results or retained external
mutation. OS output failures can interrupt a write; no utility can promise
transactional stdout against a failing sink. Output is private plaintext, not a
frozen wire protocol; no shared manifest, SDK, app or Swift CI is changed.
