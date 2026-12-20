# Caller-owned whole-run retention

`SelectRunCut` is an opt-in pure selector in package `surface` (import
`github.com/softmax-universe/coglet/sdk/surface-go`). It returns a batch index;
it does not compact or rewrite a transcript. It is the narrow Go counterpart of
`select_cut` in [the Rust memory SDK](../memory/src/diary.rs), not an implementation
of the broader [narrator/diary idea](../../docs/ideas/narrator-diary-and-run-aligned-compaction.md).

## Example

```go
batches := []surface.RunCompactionBatch{
    {RunID: "older", Seq: 40, Cost: 2},
    {RunID: "current", Seq: 41, Cost: 3},
    {RunID: "current", Seq: 42, Cost: 4},
}
cut, err := surface.SelectRunCut(batches, 2, 7)
if err != nil {
    return err // do not apply a cut on invalid input
}
// cut == 1: batches[:cut] is the older prefix; batches[cut:] is kept whole.
// Only the caller decides what, if anything, to do with those ranges.
```

`ExampleSelectRunCut` in `run_compaction_test.go` is executable.

## Contract and limits

- Supply oldest-first batches. All batches for each RunID must be contiguous;
  `a, b, a` is rejected, including when the repeated run would be discarded.
- `runsKept` must be positive. The result retains a contiguous suffix of at most
  that many runs. It never skips an expensive middle run to keep a cheaper older
  one, and never splits a run. Equality with the cost budget is accepted.
- The newest run is always retained whole, even if it alone exceeds budget.
  A zero budget is valid; zero-cost older runs fit only if the accumulated suffix
  also fits. Empty/nil input yields cut zero, but still requires positive runsKept.
- At most 8192 batches; each ID is nonempty valid UTF-8, at most 128 bytes, with
  no Unicode control characters (Unicode category Cc, as in Rust). Whitespace and
  non-control Unicode are allowed. IDs are compared exactly, without normalization.
- `Cost` is `uint32`, `Seq` is `uint64`, budget is `uint64`, and runsKept is
  `uint64` (the domain of Rust's 64-bit `usize`). The result is a Go slice index.
  Seq is carried as caller metadata only: repeats, gaps, decreasing values and
  the full uint64 range are allowed. Slice order, not Seq, determines recency.
- Costs are summed as uint64. With bounded batch count and uint32 cost, all sums
  are below uint64 overflow; ordinary addition equals Rust's saturating addition
  over this accepted domain. Budget may be `math.MaxUint64`.
- Every input is validated before selection. Errors return cut zero; that is not
  permission to act on invalid inputs. The slice and its values are not changed
  or retained. Callers must not concurrently mutate them during the call.

Inputs confer no authority. No transcript text, diary, model, summarizer,
persistence, clock, provider call, transcript rewrite or live integration is
included, and existing defaults and transport behavior are unchanged.

## Verification

From `sdk/surface-go`, run `go test ./...`. Tests cover whole-run boundaries,
oversized newest runs, exact cost/run limits, empty and invalid input, interleaved
IDs, ID/batch boundaries, input immutability and Rust-reference suffix semantics.
The parity property uses an independent longest-admissible-suffix oracle, seeded
inputs in Rust's numeric domain, and deliberately arbitrary Seq values.
