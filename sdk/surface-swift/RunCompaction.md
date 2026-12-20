# Caller-owned whole-run retention

`RunCompaction.selectCut(_:runsKept:budget:)` is an opt-in pure metadata
selector in `CogletSurface`. It returns an array index, not a rewritten
transcript. No diary, summary, model, provider, storage or runtime integration
is involved. Caller inputs confer no execution or disclosure authority.
Existing session defaults are unchanged. This is only the selector slice of
[idea #328](../../docs/ideas/narrator-diary-and-run-aligned-compaction.md).

```swift
import CogletSurface

let metadata = [
    RunCompactionBatch(runID: "old", seq: 0, cost: 3),
    RunCompactionBatch(runID: "old", seq: 1, cost: 4),
    RunCompactionBatch(runID: "new", seq: 2, cost: 8)
]
let cut = try RunCompaction.selectCut(metadata, runsKept: 2, budget: 10)
assert(cut == 2)
let retainedMetadata = metadata[cut...]
// The caller decides whether/how to act on [0, cut) in its own parallel data.
// The selector neither reads transcript text nor removes it.
assert(retainedMetadata.count == 1)
```

## Contract and limits

Input order is transcript order, oldest first. All batches for each run must be
contiguous. A previously closed run ID reappearing is an error, including in a
prefix that selection would otherwise discard. IDs are compared as exact UTF-8
bytes, not Swift's canonically equivalent String equality. No normalization,
trimming or case folding is performed.

The selector retains a contiguous suffix containing at most `runsKept` whole
runs. It adds runs from newest to oldest, stopping at the first run that would
exceed the budget or run count. It does not skip expensive runs to fit older
ones. The newest run is always retained in full even if oversized. Exact budget
fits are retained. Empty input returns 0; nonempty input never returns count.
The returned cut is 0 or a run boundary. Caller input is never mutated.

These domains match `sdk/memory/src/diary.rs`'s Rust `select_cut`:

- At most 8192 batches (`maximumBatches`); otherwise `tooManyBatches`.
- Each run ID is 1...128 UTF-8 bytes (`maximumIDBytes`), with no Unicode Cc
  controls (U+0000...001F, U+007F...009F); otherwise `invalidRunID`.
- Reappearing noncontiguous IDs produce `interleavedRunID`.
- `runsKept: UInt` is positive (Rust `usize`); zero produces `invalidRunsKept`,
  checked even for empty input. There is no artificial upper run-count cap.
- `seq: UInt64` is opaque metadata. It is neither sorted nor required to be
  monotonic/unique. `cost: UInt32` accepts zero. `budget: UInt64` accepts zero
  through `UInt64.max`. Invalid signed/out-of-range numeric values cannot be
  represented by this API; callers decoding wider types must check conversion.

At the batch bound, the maximum total cost is 8192 × UInt32.max =
35,184,372,080,640, safely within UInt64. Ordinary exact addition is therefore
equivalent to Rust's saturating accumulation for every admitted input; no
floating-point approximation or overflow is possible. Time is linear in the
bounded batch/ID bytes; auxiliary storage is bounded by the run count and ID cap.

## Verification

From the repository root:

```sh
swift test --package-path sdk/surface-swift --filter RunCompactionTests
```

Tests include whole-run boundaries, oversized newest runs, exact limits, empty
and invalid inputs, byte-distinct Unicode IDs, immutability, maximum arithmetic,
a forward suffix oracle, and a frozen matrix from Rust's reference selector.
No provider calls are needed. Existing Swift SDK CI runs the test target.
