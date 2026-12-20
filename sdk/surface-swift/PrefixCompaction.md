# Caller-owned staged prefix compaction

`PrefixController` is an opt-in, pure value API in `CogletSurface`. It holds one
prefix/cut and at most one caller-produced staged summary. It does not alter
`PlanningPrompt`, catalogs, overhead utilities, generated types, package products,
or existing defaults. It is not installed in any live request path.

## Contract

- Supply logical milliseconds explicitly to every operation. Equal timestamps
  are valid; regressing timestamps refuse without changing any state.
- Supply a trusted expiry and occupancy in a consistent unit. No wall clock,
  token estimator, provider, summarizer, keepalive, or cache-hit detection exists.
  Caller observations confer no authority or disclosure permission.
- Choose a positive UTF-8 byte cut at a Unicode scalar boundary. A cut may be
  inside an extended grapheme cluster. Bindings compare exact UTF-8 bytes, not
  Swift String canonical equivalence. The binding contains the full current
  prefix, cut and generation; a stale summary is refused even if the bytes have
  returned to a prior value.
- `stage` stores one externally produced `PrefixSummary`. It never changes the
  prefix, even after expiry. A second staged job refuses rather than replaces it.
- `observe` preserves the exact prefix bytes while `now < expiry` and occupancy
  is below the hard ceiling. At `now >= expiry` OR the inclusive ceiling,
  `observe` replaces exactly the bound cut with the summary, keeps the suffix
  bytes unchanged, increments generation and consumes the staged job once.
- Eligibility without a summary returns `.needsSummary`, leaves prefix bytes
  unchanged and advances the logical clock. It is not permission to submit an
  oversized prompt. The caller decides whether to wait, refuse, or produce work.
- `setExpiry` accepts a new caller-trusted expiry without changing prefix bytes
  or dropping a staged job. It sends nothing and claims nothing about reuse.
- All refusals are atomic, including clock regression, invalid occupancy,
  invalid cut/size/ceiling, duplicate staging, binding mismatch and generation
  exhaustion. Valid observations, including `.preserved` and `.needsSummary`,
  advance the logical clock.

Occupancy has nonzero capacity and `used <= capacity`. The ceiling is
1...10000 basis points; 9000 means 90%. Full-width integer products keep the
comparison exact up to `UInt64.max`. Prefixes are bounded to 192 KiB; summaries
must be nonblank and at most 16 KiB and 6000 Unicode scalars (not Swift Characters).
The resulting prefix must also fit 192 KiB. These allocation limits are not
provider token limits, and a summary need not be shorter than the replaced text.

## Caller assembly

```swift
var compaction = try PrefixController(
    prefix: "old history\npolicy\n", cutBytes: "old history\n".utf8.count,
    nowMilliseconds: 10, trustedExpiresMilliseconds: 100,
    hardCeilingBasisPoints: 9000)
let job = compaction.binding
// Produce this text elsewhere, under the caller's own policy and permissions.
let produced = try PrefixSummary(binding: job, text: "history digest\n")
try compaction.stage(nowMilliseconds: 11, summary: produced)
let decision = try compaction.observe(
    nowMilliseconds: 99, occupancy: PrefixOccupancy(used: 89, capacity: 100))
// decision == .preserved; no bytes were rewritten.
let assembled = compaction.prefix + currentVolatileTail
```

The caller owns the association with its prompt and any separately changing
facts/tail. Start a new controller explicitly when the source prefix/cut changes;
this API does not silently rebind work or mutate history. After activation, a
caller may explicitly stage a new job from the new `binding`. The prior job can
never be activated again by that controller, including across a valid restart.

## Restart

Use `JSONEncoder`/`JSONDecoder` (or another Codable implementation) to persist and
restore the entire controller alongside caller-owned prompt state. Decoding
validates cuts, limits, ceiling and any staged summary's exact binding before
returning a usable value. Required fields cannot be omitted; unknown fields are
refused at controller, summary and binding levels. `staged` is explicitly null
when absent. No persistence or migration is automatic.

Snapshots are structurally validated values, not authenticated records or
proofs of external history. Coherently edited snapshots and caller-supplied expiry
or occupancy are not independent evidence. No savings or provider cache-hit claim
follows from this local state machine. This implements only a bounded SDK slice
of the [source idea](../../docs/ideas/context-guru-cache-aware-compaction-and-tool-deferral.md),
not its trimming pipeline, tool deferral, cache tiering or live integration.

## Acceptance

Run `swift test --package-path sdk/surface-swift --filter PrefixCompactionTests`.
The suite covers exact warm bytes; expiry and inclusive ceiling; missing summary;
wrong prefix/cut/generation; byte-distinct canonically equivalent Swift strings;
UTF-8 scalar cuts; size and integer bounds; atomic clock/occupancy refusals;
trusted expiry updates; replay/restart before and after activation; and malformed
snapshots. These are offline value tests, not provider or native cache evidence.
