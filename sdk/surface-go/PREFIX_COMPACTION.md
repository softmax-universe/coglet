# Caller-owned staged prefix compaction

`PrefixCompaction` is an opt-in pure value helper for caller prompt assembly.
It ports the memory SDK's pre-expiry state-machine idea, not a live integration.
Existing PlanningPrompt, catalog, overhead, and default rendering APIs are
unchanged. It does not complete the broader [source idea](../../docs/ideas/context-guru-cache-aware-compaction-and-tool-deferral.md).

## Contract

- Supply recorded logical milliseconds explicitly. Successful operations advance
  one nondecreasing clock; equal times are valid. Expiry is trusted caller input,
  not an observed provider cache hit. Updating expiry does not send a keepalive.
- Choose a nonzero UTF-8 byte cut within the prefix. Only bytes before the cut
  can be replaced; the suffix is retained exactly. No Unicode normalization or
  canonical-equivalence comparison is performed. Invalid UTF-8 is refused.
- Produce a `PrefixSummary` elsewhere, using `Binding()` and its `Input()`.
  The binding includes exact prefix bytes, cut, and generation. `Stage` retains
  one job and never changes the prefix, even if already eligible. A second job
  is refused rather than overwriting work.
- `Observe` preserves prefix bytes while `now < expiry` and occupancy is below
  the hard ceiling. Eligibility is inclusive: `now >= expiry` OR
  `used * 10000 >= capacity * hardCeilingBPS`, using full-width integer products.
  Units must be consistent; capacity zero and used above capacity are invalid.
- Eligible observations return `PrefixCompactionNeedsSummary` if no job exists,
  without rewriting bytes. This is not permission to submit an oversized prompt.
  With a job, observation replaces exactly the cut, consumes the job, advances
  generation, and returns `PrefixCompactionActivated` once. A byte-identical
  replacement still consumes a generation. New work must be explicitly staged.
- Constructor, restore, and mutators validate bounds. All refusal paths leave
  controller state (including logical time and staged work) unchanged. The zero
  controller is invalid. Copies of valid controllers are independent values;
  callers serialize concurrent access to each mutable instance.

Local allocation limits are 192 KiB for prefix, 16 KiB and 6000 Unicode code
points for a nonblank summary. The assembled result must fit the prefix bound.
These are not protocol limits, token estimates, or guarantees of token savings.

## Caller assembly

```go
controller, err := NewPrefixCompaction(stablePrefix, cutBytes, nowMS, expiryMS, 9000)
if err != nil { /* refuse */ }
input, err := controller.Binding().Input()
if err != nil { /* refuse */ }
_ = input // caller explicitly obtains a summary by its own policy, elsewhere
job := PrefixSummary{Binding: controller.Binding(), Text: suppliedSummary}
if err := controller.Stage(nowMS, job); err != nil { /* refuse */ }
decision, err := controller.Observe(nextMS, PrefixOccupancy{Used: used, Capacity: capacity})
if err != nil { /* refuse */ }
_ = decision // caller handles NeedsSummary and submission policy explicitly
prompt := controller.Prefix() + currentVolatileTail
_ = prompt
```

A caller must not use an old prefix controller to hide new source content.
Start a new controller explicitly when the source prefix/cut changes; volatile
facts and tails remain the caller's responsibility. Caller input confers no
capability, disclosure permission, execution authority, or submission approval.
There is no summarizer, provider call, wall clock, timer, persistence backend,
keepalive, or claim of live cache hits in this helper.

## Restart

Persist `Snapshot()` alongside the matching caller prompt state. Encode/decode
that value using the caller's storage policy, then call
`RestorePrefixCompaction(snapshot)` before using it. Restoring validates version,
UTF-8 cuts, limits, source/current suffix equality, initial-generation equality,
activated summary bounds, and staged binding/generation/result bounds. Returned
snapshot jobs and restored jobs do not alias controller state.

Snapshots are trusted values, not authenticated history. A well-formed snapshot
cannot prove its historical generation, logical time, expiry, or summary truth;
callers must preserve those inputs and reject untrusted storage themselves.
Decode failures must be handled before restore; do not silently replace them
with a fresh controller. Invalid restore returns an error and an invalid zero
value, not a partially recovered controller.

## Verification

Run from this directory:

```sh
go test -run PrefixCompaction -v .
go test ./...
```

The tests cover exact warm bytes, expiry/ceiling boundaries, absent work,
byte/cut/generation mismatches, multibyte cuts and canonical-equivalence refusal,
integer/allocation limits, atomic clock/occupancy refusals, expiry updates,
value-copy isolation, restart before/after activation, and corrupt snapshots.
They prove only local deterministic behavior, not provider performance or reuse.
