# Offline recorded-vector recall

`SelectEmbeddingRecall(records, query, vectors, nowMS)` is a separate opt-in
selector; `SelectRecall` remains lexical/tag-only and unchanged. It consumes
already-authorized `RecallRecord` snapshots and caller-supplied recorded int16
vectors. It never calls an adapter/provider, opens a journal, reads a clock,
persists state, grants authority, or automatically injects prompt context.

This is a bounded local SDK phase of [the memory recall idea](../../docs/ideas/memory-recall-and-forgetting.md)
(#382), not acceptance or closure of the broader store/reader/forgetting design.

## Public usage

```go
records := []surface.RecallRecord{{
    ID: "cat", Text: "the cat sat on the warm mat",
    WeightPermille: 1000, Pinned: true,
}}
vectors := []surface.RecordedRecallVector{
    {Key: "cat", Vector: []int16{1000, 100, 0}},
    {Key: "query", Vector: []int16{1000, 150, 0}},
}
query := surface.EmbeddingRecallQuery{
    RecallQuery: surface.RecallQuery{Text: "kitten", Seed: 7, Limit: 2},
    QueryKey: "query", BaselinePPM: 300000,
}
hits, err := surface.SelectEmbeddingRecall(records, query, vectors, 0)
if err != nil {
    return err // no partial hits on refusal
}
// hits[0] is cat, score 2994, despite no shared words.
// The caller explicitly decides whether/how literal hit.Text enters context.
_ = hits
```

The complete executable `ExampleSelectEmbeddingRecall` in
[embedding_recall_test.go](embedding_recall_test.go) needs no provider or credentials:

    cd sdk/surface-go
    go test -run '^ExampleSelectEmbeddingRecall$' -v .

## Deterministic semantics

Keys match exact UTF-8 bytes without normalization. A vector key equal to a
record ID supplies that record's vector; `QueryKey` must name a recorded vector.
A slice, rather than a map, makes duplicate vector keys detectable. Unused
entries are allowed but fully validated. Query and record keys may coincide.
The helper neither verifies the recordings' provenance nor authorizes any data;
callers must establish both before supplying records or vectors.

For vectors a and b, cosine in ppm is signed integer division toward zero:

    dot(a,b) * 1000000² / floor(sqrt(norm2(a) * norm2(b) * 1000000²))

This matches `sdk/memory/src/recall.rs`, including integer-square-root rounding;
it is not float cosine or a product of individually rounded norms. Missing
record vectors, unequal dimensions, and zero norms contribute zero. A missing
query vector refuses, even for zero hits. Negative cosine contributes zero.
`BaselinePPM` is explicit, 0..999999; use 300000 for the Rust store default.
Zero means zero baseline, not an implicit default. Similarity contributes
`max(cosine-baseline,0)*3000/(1000000-baseline)`, truncated as integers.

The score is `(sharedWords*1000 + sharedTags*2000 + similarity)*weight/1000`.
Words/tags use the existing lowercase ASCII alphanumeric term sets, and weight
is applied after summing components. Positive embedding-only scores qualify.
Score is not multiplied by chance. Unpinned records instead pass the existing
FNV-1a(seed little-endian bytes || ID) draw against the fixed-point FSRS chance.
Time is caller-supplied event milliseconds; forgetfulness converts event time
to memory time with saturating uint64 arithmetic. Pinned records never fade,
but still require positive relevance. Results sort by descending score then
ascending raw UTF-8 ID bytes, independently of record/vector input order.

## Bounds and ownership

All inputs are validated before output, including `Limit=0`, unmatched records,
pinned timestamps, and unused vector entries. Refusal returns nil hits plus an
error. Limits are local SDK bounds, not new wire/ABI or permission rules:

- At most 4096 vector entries; every vector has 1..64 int16 dimensions.
- Keys/record IDs: nonempty valid UTF-8, no Unicode controls, at most 128 bytes;
  duplicate vector keys or record IDs refuse even if values are identical.
- Existing record/query bounds: 2048 records, 2048 record text bytes (nonempty),
  4096 query text bytes; valid UTF-8; at most 8 tags of 128 bytes and at most 8
  distinct tag terms. Weight is 1..100000 permille; forgetfulness 0..1000000.
- `nowMS` must be at least every record's `LastUsedMS`. Cross-call event ordering
  remains the caller's responsibility. Stability supports the full uint64 range.
- `Limit` is 0..8; larger values refuse rather than truncate the request.

Hits own their values and inputs are neither modified nor retained. Callers
must serialize mutations of input slices during selection. Text remains literal;
escape it for the intended output destination. No new persistence, global state,
provider dependency, prompt policy, or authorization boundary is introduced.

Acceptance:

    go test -run '^TestEmbeddingRecall' -v .
    go test ./...

The six named tests cover Rust cosine vectors (including int16 extremes and
integer rounding), embedding-only ranking, baseline/missing vectors, seed/weight/
tie parity, whole-input validation and zero limits, and JSON-recorded offline
replay with input permutation and ownership checks.
