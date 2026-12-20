# Caller-owned recall initialization and explicit use

Import `coglet_surface.recall_reinforcement` directly. This opt-in, offline SDK
helper is a bounded phase of [memory recall](../../docs/ideas/memory-recall-and-forgetting.md),
not full acceptance or closure of issue #382. It does not call Go or a provider.
It composes with the existing local lexical `recall_selection` helper without
changing selection, retention-decay, memory views, the index, wire, or runtime.

## Executable example

From the repository root, with the Python SDK installed:

```sh
python3 sdk/surface-python/examples/recall_reinforcement.py
```

The example serializes authorized input state, selects at injected event time,
explicitly touches only records the caller actually used, and replays identical
outputs without a provider. Selection itself never increments a use counter.
A hit is only a suggestion: do not touch a selected record unless actually used.

## API and integer semantics

- `initialize_recall(id, text, kind=..., now_ms=..., clock_ms=0, ...)` returns
  `RecallMemory(record, kind, created_ms, uses=0)`. `record` is the existing
  `RecallRecord`, ready for `select_recall`. Kind is exactly `episode` or `fact`.
- Initial stability is one day for an episode, four days for a fact, multiplied
  by weight in permille, with integer division by 1000, clamped to
  `[1, 3650 * DAY_MS]`. Weight is 1..100000, so valid initial values do not reach
  either clamp today. There are no floating-point operations.
- `touch_recall(records, touch_ids, now_ms=..., clock_ms=...,
  forgetfulness_permille=1000)` returns `RecallBatch(records, clock_ms)`.
  Records remain in input order. All returned records are detached copies;
  tags are immutable tuples. No input mutation or reference retention occurs.
- Chance reuses the SDK's Rust-compatible integer square root:
  `isqrt(81*s*PPM*PPM // (81*s + 19*t))`. Ten unused episode-days give 546711 ppm,
  not 500000. Memory elapsed is `(now-last_used)*forgetfulness//1000`, saturated
  to u64. Forgetfulness is 0..1000000; zero freezes fading, not use counting.
- Each touched stability becomes `s*(PPM + 15*(PPM-chance))//PPM`, capped at ten
  memory-years. Pinned chance is PPM, so pinned stability does not grow. Every
  explicit use advances `last_used_ms` and increments `uses`, saturating at u32
  max, including pinned records and repeated calls at the same logical time.

## Refusals and caller responsibilities

Only exact dataclass record types, plain lists/tuples, plain strings, exact ints
(not bool), and bool pinned flags are accepted. Every call validates the entire
batch, including unused/pinned records and empty touch lists. At most 2048 records
and 2048 touch IDs are accepted; duplicate record/touch IDs and unknown touch IDs
refuse with `ValueError`. The existing selection text/tag/ID bounds also apply
(2048 text UTF-8 bytes, 128 ID bytes, eight tags of 128 bytes/eight tag terms).
Stability must be 1..ten memory-years; uses must fit u32; created/last-used times
and the anchor must fit u64, with `created <= last_used <= clock_ms <= now_ms`.
Malformed state, regressed time, and over-limits refuse atomically; no partial
batch or advanced anchor is returned. Initialization rejects `now_ms < clock_ms`.

Required invariant: retain the returned logical clock and pass it into the next
operation, even for empty batches. For initialization, advance your caller-owned
anchor to `now_ms` after success. Serialize access to mutable input containers.
The helper cannot detect a caller lying about or discarding its previous anchor;
it has no storage, wall clock, or global clock. Initialization is not insertion:
the caller must enforce uniqueness against existing records before accepting a
new one. The helper validates structural history, not authenticity or reachability
of caller-supplied metadata. Persist/replace the successful result transactionally
in the caller's own store if needed; this is an in-memory all-or-nothing transform,
not a database transaction.

Authorize the entire input batch before calling. Labels, kinds, IDs, selection,
and pinned flags grant no authority. No reader/group visibility, embeddings,
rendering, automatic forgetting, provider calls, network, storage, randomness,
background work, or automatic prompt injection is provided. Treat recalled text
as untrusted data. A provider-offline replay demonstrates this local helper only,
not the complete memory design or live integration.

Acceptance tests are `EpisodeFactInitialization`, `RustGrowthVectors`,
`WeeklyReuse`, `PinnedAndSaturation`, `BatchRefusalIsAtomic`, and
`OfflineSelectionReplay` in `tests/test_recall_reinforcement.py`; they run under
both unittest discovery and pytest.
