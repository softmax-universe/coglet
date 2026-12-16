# Caller-owned outcome-weighted retrieval influence

This is an opt-in local Go counterpart of [the memory SDK reference](../memory/src/influence.rs), limited to the retrieval-influence component of [the MemCryst idea](../../docs/ideas/minimal-invoke-harness-and-memcryst-skill-coevolution.md). It does not implement the parent idea's recursive invoke, policy compilation, hub memory integration, or production persistence.

## Ownership and usage

`InfluenceLedger` accepts only caller-supplied, already-authorized `InfluenceCandidate{ID, Revision}` pairs. It never reads records, infers authorization, adds/removes candidates, rewrites text/provenance, calls a provider, or injects a prompt. The caller keeps its own record map and explicitly joins ranked identities back to unchanged records. A weight is evidence about prior outcomes, not a grant or instruction.

1. Obtain and authorize up to eight candidates yourself.
2. `ledger.Serve(episode, candidates)` ranks the exact supplied set and records the exact identities served. Episodes are positive uint64 values, strictly increasing (gaps allowed).
3. `ledger.RecordOutcome(episode, id, revision, score)` folds signed permille in `[-1000,1000]`. Feedback can only name a served pair. Repeating the same score is `InfluenceDuplicate`; a different score is `ErrInfluenceConflict`.
4. `ledger.Rank(candidates)` reorders a newly supplied authorized set without mutation. Sort is weight descending, then UTF-8 ID ascending. Unknown or other-revision weights are zero.
5. Explicitly consume the returned identities in your own planner, if wanted. The executable `ExampleInfluenceLedger` in [influence_test.go](influence_test.go) records 50 episodes and then builds a `PlanningPrompt` observation list from ranked output, preserving all text/provenance. Helpful and unhelpful weights become `925925` and `-925925`, reversing the initial ID ordering. No provider is invoked.

The zero value works. Ledger value copies share immutable private state; subsequent mutations replace state, not shared maps. Serialize concurrent access externally. Returned values and snapshots cannot mutate the ledger. No method consults time, randomness, a global reader, or a network.

## Arithmetic, revisions and replay

For the current exact revision, `weight_ppm = sum_permille * 1000 / (count + 4)`, truncating toward zero. `InfluenceBoostedScore` optionally composes a base relevance score using `base * (1000000 + clamp(weight, -1000000, 1000000)/2) / 1000000`, with uint64 saturation and no intermediate overflow. `Rank` itself does not use a base score.

Serving a newer revision resets its tally to zero; serving an older revision refuses. Unapplied feedback for an old revision is stale. Previously applied feedback is still duplicate/conflicting before the stale check, matching the reference. Ranking alone never changes tracked revision state.

The oldest episode is evicted when the 256-episode window fills. Folded weights and an eviction high-water mark survive. Feedback at/below that mark refuses as evicted (including gaps), and no old episode number can be served again. Unscored records are pruned only when the record ceiling would be exceeded and no retained episode references them. Scored records are never silently dropped.

## Bounds and atomic refusal

All limits are fixed: 128 UTF-8 bytes per nonempty ID (no Unicode control characters), eight candidates per call/episode, 2,048 tracked records, 256 retained episodes, 1,000,000 outcomes per revision, and 1,048,576 snapshot bytes. Revision zero and duplicate candidate IDs refuse. Input counts and ID bounds are checked before ranking or cloning. Private state is always bounded; mutation builds a bounded replacement, checks the snapshot byte ceiling with a streaming writer, and only then swaps state. Any error leaves tallies, revisions, eviction, episode numbering and snapshots unchanged. The byte ceiling may be reached before the count ceilings with long IDs.

`Encode` returns compact canonical JSON. `DecodeInfluenceLedger` first bounds input bytes, then parses and validates all counts, IDs, scores, revisions, episode/watermark relations and tally residuals. It requires an exact byte-for-byte canonical re-encoding, refusing whitespace, unknown/missing/duplicate fields, null maps, alternative number/escape forms and noncanonical ordering. Episode keys sort numerically; record IDs sort by UTF-8 bytes. The format and FNV-1a `Digest` match the Rust reference. Digest is replay equality only, not authentication; snapshots remain caller-owned trusted input, not a persistence or security boundary. Restoration is a constructor, so failure cannot partially overwrite an existing ledger.

## Verification

Run `cd sdk/surface-go && go test ./...`.

Named coverage: `TestInfluenceCrossLanguageVectors`, `TestInfluenceRevisionAndFeedbackRefusals`, `TestInfluenceEvictionAndSnapshotReplay`, `TestInfluenceCandidateBoundsAndAtomicity`, `TestInfluenceRecordLimitAndPruning`, `TestInfluenceExtremeTallyAndOutcomeBound`, `TestInfluenceMalformedRestoration`, `TestInfluenceSnapshotBoundAtomic`, and `ExampleInfluenceLedger`.
