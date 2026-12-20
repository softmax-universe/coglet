# Caller-owned retrieval influence

`InfluenceLedger` is an opt-in, in-memory value over exact caller-supplied
`InfluenceCandidate(id:revision:)` pairs. Supply only records you already obtained
and authorized. The ledger has no provider, network, reader lookup, authority
inference, persistence or automatic prompt integration. It cannot add candidates,
change record text/provenance or grant access. This implements only the retrieval
influence component of the MemCryst idea, not recursive invoke, skill compilation,
production memory integration or the full parent proposal.

## Application-owned usage

The executable `InfluenceTests.testFiftyEpisodePlanningUsageDoesNotRewriteRecords`
records 50 episodes with helpful/unhelpful outcomes, checks weights +925925/-925925,
then explicitly joins ranked identities back to the application's unchanged records
and consumes them in `PlanningPrompt.observations`. The caller decides whether to
build a prompt; the ledger never does so automatically. Minimal equivalent:

```swift
var ledger = InfluenceLedger()
let candidates = [InfluenceCandidate(id: "a-unhelpful", revision: 1),
                  InfluenceCandidate(id: "z-useful", revision: 1)]
for episode in 1...50 {
    _ = try ledger.serve(episode: UInt64(episode), candidates: candidates)
    _ = try ledger.recordOutcome(episode: UInt64(episode), id: "a-unhelpful",
                                revision: 1, scorePermille: -1000)
    _ = try ledger.recordOutcome(episode: UInt64(episode), id: "z-useful",
                                revision: 1, scorePermille: 1000)
}
let ranked = try ledger.rank(candidates) // useful first; same identity set
// Application explicitly selects and joins these IDs/revisions to its records.
// Feed that unchanged text/provenance to a planner only if appropriate/authorized.
```

## Arithmetic and replay contract

Each current revision retains count and signed-permille sum. Weight in integer ppm
is `sum * 1000 / (count + 4)`, truncating toward zero, matching
`sdk/memory/src/influence.rs`. Rank is weight descending, opaque UTF-8 ID ascending.
Swift normalization-equivalent IDs remain byte-distinct. Unknown/different revision
weights are zero. `boostedScore` composes a relevance score with a weight clamped to
+/-1000000, using the reference's [0.5,1.5] factor, truncation and UInt64 saturation.

Serving a newer revision resets its tally; older serving refuses. Feedback must
name an exact served pair. A first outcome on an obsolete revision refuses stale;
an already-applied identical outcome stays an idempotent duplicate, even after a
revision transition (reference precedence). A different score conflicts. Scores
outside -1000...1000 refuse. Unknown/unserved/revision-mismatched episodes refuse.

Episode numbers are positive UInt64 and strictly increasing, not clocks. Eviction
retains the anti-replay high-water mark and folded weights. Feedback on an evicted
number refuses; a number at/below the last episode cannot be reused. Zero-weight
unreferenced records may be pruned only on record-capacity pressure; scored records
are never pruned. All mutating refusals leave canonical bytes unchanged.

## Finite limits and snapshots

- IDs: 1...128 UTF-8 bytes, no Unicode C0/C1 control scalars.
- Candidate input/output and served pairs per episode: at most 8; rank accepts empty,
  serve does not. Duplicate IDs and revision zero refuse.
- State: at most 2048 records and 256 retained episodes, FIFO eviction.
- Outcomes per current revision: at most 1000000. Arithmetic is bounded Int64.
- Snapshot input/output: at most 1048576 bytes. Decode checks bytes before parsing;
  state collections and individual fields are validated before use. Serialization
  work has a finite state-derived ceiling; over-limit output never commits state.

`encode()` emits compact JSON with sorted keys, UTF-8-ID-ordered record/served
arrays and episode-number-ordered episodes. `decode(_:)` checks version, bounds,
ordering/uniqueness, references, scores, tally arithmetic and retained/residual
outcome consistency, then requires exact canonical re-encoding. Unknown/missing
fields, duplicate keys, reordered arrays, alternate number spellings and whitespace
cannot survive exact-byte comparison. No public Codable conformance bypasses this.
The format is SDK-local, not Rust's snapshot wire format or a frozen protocol.
Snapshots provide deterministic replay, not authenticity or authorization. Callers
own snapshot custody and may explicitly store bytes outside this API.

Verification:

    swift test --package-path sdk/surface-swift --filter InfluenceTests
