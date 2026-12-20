# Recorded embedding recall (Swift)

This offline, opt-in advisory command calls the shipped
[`EmbeddingRecall.select`](../../sdk/surface-swift/Sources/CogletSurface/EmbeddingRecall.swift)
API. It does not generate vectors or implement another selector. The caller must
already be authorized to read every record and must explicitly decide whether to
render any returned hit. No network, provider, clock, persistence, discovery,
automatic prompt insertion, forgetting, or new access authority is involved.
This is a bounded replay tool, not runtime integration or completion of the broader
[memory recall idea](../../docs/ideas/memory-recall-and-forgetting.md).

## Run

Requires Swift 6.0 or later. From the repository root:

```sh
swift test --package-path tools/embedding-recall-swift
swift run --package-path tools/embedding-recall-swift embedding-recall tools/embedding-recall-swift/Fixtures/ranking.json > /tmp/recall-first.json
swift run --package-path tools/embedding-recall-swift embedding-recall tools/embedding-recall-swift/Fixtures/ranking.json > /tmp/recall-second.json
cmp /tmp/recall-first.json /tmp/recall-second.json
cmp /tmp/recall-first.json tools/embedding-recall-swift/Fixtures/ranking.expected.json
```

Build diagnostics go to stderr. The executable accepts exactly one regular local
file path (no stdin mode, flags, directories, devices, or FIFOs). On success stdout
is one compact JSON hit array with sorted field keys and a final newline. On any
input refusal it exits 2, writes a fixed diagnostic to stderr without payloads or
paths, and leaves stdout empty. It validates the whole input before writing output.
Repeated execution of the same recording with the same build is byte-identical;
no cross-toolchain floating-point serialization guarantee is implied.

## Input and provenance

The committed fixture contains synthetic vectors only. Its hand-computed scores
are aligned = 3, lexical = 2, plain = 1.5; opposite and baseline have zero score and
are excluded. The wire shape is a single JSON object (not JSONL):

```json
{"provenance":"synthetic-example","query":{"vector":[1,0],"baselineSimilarity":0.25,"embeddingWeight":2,"limit":8},"records":[{"id":"aligned","vector":[1,0],"baseScore":0,"weight":2}]}
```

All fields are mandatory; unknown fields are refused at every object level.
`provenance` is the caller's explicit label for the origin of both the query and
recorded vectors: 1–256 UTF-8 bytes, no controls, not whitespace-only. It is not
verified identity, authorization evidence, or echoed into hits. Keep the complete
input for replay, not just selected IDs. The tool never fetches missing vectors.
Numbers must be JSON numbers, not strings, booleans or null. `limit` must use an
integer token (not decimal/exponent spelling). Numeric tokens are at most 64 bytes
and must convert to finite Double values.

## Bounds and SDK semantics

The command admits at most 4 MiB of UTF-8 without BOM, JSON depth 6 (root depth 0),
and 262,144 value nodes (each container/scalar counts once). Duplicate object keys,
including escaped aliases, malformed escapes, invalid UTF-8, lone surrogates,
truncation, trailing data and non-JSON numbers are refused. Object keys use Swift
String equality, so canonically equivalent keys are also refused. These transport
budgets can be stricter than the SDK's component ceiling.

The SDK enforces at most 2,048 records, 4,096 dimensions, 1,048,576 total components
including the query, and 8 hits. IDs are nonempty, control-free, at most 128 UTF-8
bytes, and unique by raw UTF-8 bytes. Canonically equivalent but byte-distinct IDs
are distinct. Query and record dimensions must match; every vector must be finite
and nonzero. Baseline similarity is in [-1,1], embedding weight and record weight
in [0,100], base score in [0,1000000], and limit in [0,8]. Every record is checked,
even if unselected, zero-weighted, or limit is zero.

The SDK computes `(baseScore + max(0, cosine - baselineSimilarity) * embeddingWeight)
* weight`, retains positive scores only, and sorts descending score then ascending
raw UTF-8 ID. Input permutation does not change output. No Unicode normalization,
parallel reduction, calibration inference or hidden defaults are introduced.

Tests invoke the actual executable subprocess and compare committed expected
bytes, hand-computed ranks, baseline exclusion, raw UTF-8 ties, permutations and
atomic boundary refusals. The package depends only on the local shipped SDK;
there are no external package dependencies.
