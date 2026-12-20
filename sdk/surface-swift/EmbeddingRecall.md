# Recorded-vector embedding recall

`EmbeddingRecall.select` is an opt-in, pure selector over caller-owned, already
authorized records and recorded vectors. It implements the embedding contribution
from [memory recall](../../docs/ideas/memory-recall-and-forgetting.md), alongside
rather than changing [RecallSelection.swift](Sources/CogletSurface/RecallSelection.swift).
It does not change ADR-0048's index contract or authorize access to any record.

## Inputs and score

The caller retains an `EmbeddingRecallQuery` and `[EmbeddingRecallRecord]` in its
own replay event. Each record has an opaque ID, vector, caller-computed
`baseScore` (for example lexical/tag relevance), and `weight`. Query calibration
supplies `baselineSimilarity`, `embeddingWeight`, and output `limit`.

    score = (baseScore + max(0, cosine(query, record) - baselineSimilarity)
                        * embeddingWeight) * weight

Only positive scores enter top-K. A cosine at or below baseline contributes
nothing; a record can still rank via positive base relevance. Zero scoring
weights are valid. Baseline endpoints -1 and 1 are inclusive. This is excess
cosine, not an automatic model-dependent baseline estimator or a division by
`1 - baseline`.

Order is descending score, then ascending raw UTF-8 ID bytes. Canonically
equivalent Unicode spellings remain distinct IDs. Input order and randomized
Swift hashing do not influence results. Duplicate raw IDs, empty IDs and Unicode
control characters are refused. ID text is data, never an instruction.

Finite vectors are normalized by their largest absolute component before
computing the Euclidean norm. This avoids overflow/underflow for huge/subnormal
magnitudes. Zero vectors are refused rather than assigned an arbitrary cosine.
Components are accumulated in recorded order and cosine is clamped to [-1, 1]
for floating rounding. Replay guarantees the same results with the same recorded
inputs on the same floating-point implementation; it does not promise bit-identical
floating scores across different languages, architectures or compiler math modes.

## Inclusive bounds and refusal

- At most 2,048 records, 128 UTF-8 bytes per ID, and 8 hits (zero hits allowed).
- Each vector has 1 through 4,096 dimensions; every record matches the query.
- At most 1,048,576 total components, including the query. With 4,096 dimensions,
  this permits 255 records, not 2,048. Both limits apply.
- `baseScore` is in [0, 1,000,000]; record and embedding weights are in [0, 100].
- Baseline is in [-1, 1]. All vector components and scalar inputs must be finite.

All records, including irrelevant records, zero-weight records and the tail
beyond K, are validated even when the requested output is zero. Invalid input
throws `EmbeddingRecallError` without partial results or mutation. Codable types
are passive recorded data: decoding alone is not validation; always call select.
Hard bounds constrain work after caller allocation, not the caller's allocation.
Maximum scored values remain finite under these bounds.

## Explicit offline use

```swift
let recorded = [
    EmbeddingRecallRecord(id: "stock", vector: [1, 0], baseScore: 1),
    EmbeddingRecallRecord(id: "other", vector: [0, 1])
]
let query = EmbeddingRecallQuery(vector: [1, 0], baselineSimilarity: 0.25)
let hits = try EmbeddingRecall.select(recorded, query: query)
// The caller may now render hits as observations, after its own authorization.
```

There is no provider/model, network, wall clock, host persistence, automatic
forgetting/reinforcement, prompt injection or index mutation here. The caller
records adapter outputs before selection and retains them, the query and
calibration for replay. It may store returned IDs/scores using a sorted-key
`JSONEncoder`; the helper does not own a journal or digest authority.
`EmbeddingRecallTests.testRecordedOfflineReplayHasIdenticalSerializedDigestAndPreservesInputs`
serializes and restores recorded inputs, replays with no provider object,
compares exact serialized output bytes and a non-security FNV-1a checksum, and
checks success/refusal input preservation.

## Verification

    swift test --package-path sdk/surface-swift --filter EmbeddingRecallTests
    swift test --package-path sdk/surface-swift --filter RecallSelectionTests
    python3 scripts/check_structure.py

Tests cover hand-computed ranking, baseline equality/exclusion, weighted base
relevance, top-K raw-byte ties, reversed input, NaN/infinities, dimension mismatch,
zero vectors, extreme finite magnitudes, invalid calibration, duplicate IDs,
exact/over byte/record/dimension/component/output limits and offline replay.
