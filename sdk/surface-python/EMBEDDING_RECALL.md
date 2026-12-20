# Recorded-vector embedding recall

`coglet_surface.embedding_recall` is an opt-in pure selector for the embedding
ranking portion of [memory recall](../../docs/ideas/memory-recall-and-forgetting.md).
It imports directly, without changing package exports, wire types, manifests,
privacy policy, or ADR-0048's index. This does not implement all of issue #382.

The caller must authorize the entire batch before invoking the selector. Labels
and recorded vectors are not authorization or proof of recording. Text remains
unrendered data; the caller owns perspective, prompt construction and injection
safety. Selection does not touch history, grow stability, forget, persist, invoke
a provider, or create authoritative memory. The caller records adapter output
and supplies those same recorded values during replay. No adapter must be
available to select them.

## API and deterministic arithmetic

Import `EmbeddingRecord`, `EmbeddingHit`, and `select_embedding_recall` from
`coglet_surface.embedding_recall`.

- A record has `id`, `text`, `vector`, and `weight_permille` (default 1000).
- `select_embedding_recall(records, query_vector, *, baseline_ppm=300000,
  limit=8)` returns an immutable tuple of frozen hits: `id`, `text`, `score`,
  `similarity_ppm`.
- Vectors use recorded signed 16-bit integer components. Floating point values
  (including finite floats), bools, NaN and infinity are refused, not quantized.
  If a provider produces floats, the caller must choose and record its own
  quantization before invoking this API; replay uses the recorded integers.
- Integer cosine follows `sdk/memory/src/recall.rs`: let `dot` be the dot
  product, `A` and `B` the sums of squares. The denominator is
  `isqrt(A * B * 1000000**2)`. Similarity is
  `dot * 1000000**2 / denominator`, truncated toward zero; a zero denominator
  yields zero similarity. This integer approximation deliberately differs from
  floating-point cosine rounding (e.g. `[1,1]` vs `[1,0]` yields 707107 ppm).
- Relevance is `max(0, similarity_ppm - baseline_ppm) * 3000 //
  (1000000 - baseline_ppm)`. Similarity at or below baseline contributes nothing.
- Score is `relevance * weight_permille // 1000`. Zero final scores are excluded,
  including positive evidence that quantizes to zero. Zero vectors cannot qualify.
- Hits sort by descending score then ascending ID (Python string code-point
  order); input order never breaks ties. Limit zero returns no hits but still
  validates every input. This is embedding-only ranking, not combined lexical
  ranking or FSRS sampling; use the separate lexical recall helper for that API.

## Refusal and resource bounds

All containers must be exact plain lists/tuples, records exact `EmbeddingRecord`,
strings exact `str`, and all numeric inputs exact `int`. Subclasses and generators
are refused without invoking their iteration/arithmetic hooks. Every record is
validated before scoring, including candidates that would not be returned.
Invalid input raises `ValueError` atomically without mutating or retaining input.
Callers must serialize access to mutable input lists during a call.

| Input | Bound (inclusive unless noted) |
| --- | --- |
| Records | 0..2048; unique IDs |
| Vector dimension | 1..256; all equal to query dimension |
| Component | -32768..32767 |
| Baseline ppm | 0..999999 |
| Weight permille | 1..100000 |
| Limit | 0..8 |
| ID | 1..128 UTF-8 bytes, no C0/DEL/C1 controls |
| Text | 1..2048 UTF-8 bytes |

Lone surrogates, duplicate IDs, dimension mismatches and oversized batches are
refused, never clamped. Bounds are checked before expensive allocation/scoring.
At most 2048*256 component checks/dot-product terms per phase are needed.
Returned ID+text is bounded by `8*(128+2048)` UTF-8 bytes, without vector copies
or retained mutable references. Arithmetic is bounded integer arithmetic only.

## Caller-owned recording and replay example

```python
from dataclasses import asdict
from hashlib import sha256
import json
from coglet_surface.embedding_recall import EmbeddingRecord, select_embedding_recall

# These bytes came from the caller's recorded adapter results, not a live call.
recording = '{"query":[1,0],"records":[{"id":"note","text":"blue notebook","vector":[3,4],"weight_permille":1000}]}'
event = json.loads(recording)
rows = [EmbeddingRecord(**row) for row in event['records']]
hits = select_embedding_recall(rows, event['query'], baseline_ppm=200000)
assert hits[0].score == 1500
output = json.dumps([asdict(h) for h in hits], sort_keys=True, separators=(',', ':'))
digest = sha256(output.encode('utf-8')).hexdigest()
# Re-executing with the same recording gives identical output bytes and digest,
# with no provider, wall clock, network or persistent authority involved.
```

Acceptance tests are in `tests/test_embedding_recall.py`: hand-computed weighted
ranking, baseline exclusion, zero vectors, ties/top-K, exact and adversarial
bounds, full validation before scoring, input preservation, detached immutable
output and serialized replay with sockets disabled. Run from this directory:

```sh
uv run --locked pytest -q tests/test_embedding_recall.py tests/test_recall_selection.py
```
