# Caller-owned prompt retention

Two opt-in modules expose bounded subsets of [run-aligned compaction](../../docs/ideas/narrator-diary-and-run-aligned-compaction.md)
and [cache-aware compaction](../../docs/ideas/context-guru-cache-aware-compaction-and-tool-deferral.md).
They do not complete either issue. They perform no network/provider calls,
credential access, transcript storage, persistence, summarization, or automatic
SDK integration. They confer no disclosure authority. No measured cache savings
or cache hits are claimed.

## Run-aligned selector

`run_compaction::select_cut(&batches, runs_kept, budget)` returns the first retained
batch index. The caller may summarize `[0, cut)` and keeps `[cut, len)` raw.
`Batch` contains only a UTF-8 `run_id`, opaque `seq: u64`, and `cost: u32`.
Slice position orders batches; sequence values need not be monotonic. All batches
are validated, including those that would be discarded: at most 8192 batches,
IDs of 1..=128 UTF-8 bytes without Unicode control characters, and no run
reappearing after a different run begins. `runs_kept` must be positive.

The selector retains a contiguous suffix of whole runs, newest first. It always
keeps the newest run even when that run alone exceeds the budget. It never skips
an expensive intervening run to fit an older run. Empty input returns zero.
Costs are caller-chosen consistent units, not estimates made by the SDK. The
accepted maximum sum `8192 * u32::MAX` fits exactly in `u64`; no rounding or
saturating arithmetic is needed. On error there is no usable cut.

This adapts `sdk/memory/src/diary.rs::select_cut` without importing Memory: that
crate owns diary/timeline state and is not a dependency of the surface SDK.

## Warm-prefix controller

`prefix_compaction::Controller::new(prefix, cut_bytes, now_ms, expires_ms, bps)`
binds one caller-owned prefix to a nonzero UTF-8 byte cut and a ceiling in
1..=10000 basis points. Prefix allocation is bounded to 192 KiB. The caller
converts a run index to a byte cut using its own exact prompt assembly; the two
units are intentionally not conflated. The suffix after the cut remains exact.

1. Obtain `binding()` and give `binding.input()?` to an external summarizer under
   the caller's own disclosure policy. A binding is exact prefix bytes, cut, and
   generation, not a digest, grant, or authenticated history record.
2. `stage(now_ms, Summary { binding, text })` accepts one caller-produced job.
   Summary text must be nonblank, <=16 KiB and <=6000 Unicode scalar values.
   Staging never changes prefix bytes, even after expiry. A second job refuses.
3. `observe(now_ms, Occupancy { used, capacity })` preserves a warm prefix below
   the hard ceiling. At `now_ms >= expires_ms` OR the inclusive ceiling
   `used * 10000 >= capacity * bps`, it consumes the staged job and replaces
   exactly the cut. Full `u128` products preserve exactness at `u64` extremes.
   Without a job it returns `NeedsSummary`, not permission to submit an oversized
   prompt. Capacity must be positive and used cannot exceed it.
4. `set_expiry` records a trusted caller observation without clearing staged work
   or sending keepalives. Time is explicit logical milliseconds; equal times are
   allowed, regressed times refuse. No wall clock is read or cache reuse inferred.

Every failed operation leaves the controller unchanged. Activation increments
generation even for a byte-identical replacement, so a completed job cannot be
reused. There is no silent rebinding: create another controller explicitly for a
different source prefix/cut. Summaries need not be shorter; content correctness,
prompt submission budgets, and summary production remain caller responsibilities.

## Restart and boundaries

`snapshot()` returns an independent version-1 value; callers choose serialization
and trusted storage. `Controller::restore(snapshot)` validates all cuts, bounds,
ceiling, original suffix invariance, unactivated source equality, activated
summary bounds, and any staged job's exact binding/generation. A controller cannot
be constructed by deserializing unvalidated internal state. Snapshot/binding/summary
JSON rejects unknown fields. Callers must bound serialized input before decoding
because a JSON decoder can allocate strings before controller validation.

Snapshots are not authenticated. Validation cannot prove historical time,
generations, or prevent rollback to an older valid snapshot; the caller must
retain clock/storage custody. No security, wire or ABI contracts are changed.

## Example and checks

The public [prompt retention example](examples/prompt_retention.rs) uses both
modules: choose a whole-run cut, map it to bytes, stage caller-provided text,
preserve while warm, serialize/restore, and activate at expiry.

    cargo run --locked -p coglet-surface-rust --example prompt_retention
    cargo test --locked -p coglet-surface-rust --test compaction
    cargo test --locked -p coglet-surface-rust
    python3 scripts/check_structure.py

Named integration tests cover hand-checked cuts, discarded-metadata refusal,
exact integer extremes, warm/expiry replay, inclusive ceilings and lifetime
extension, atomic refusal and stale jobs, UTF-8 cuts and allocation limits, and
malformed snapshots/generation exhaustion. No provider savings benchmark is
included. Diary narration, tool deferral, timeline mutation and live wiring are
out of scope.
