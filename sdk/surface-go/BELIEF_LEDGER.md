# Caller-owned local belief ledger

`BeliefLedger` is an opt-in in-process utility, separate from the Surface operation
`Ledger`. It ports only the bounded timed local SDK contract in
[the Rust belief ledger](../memory/BELIEF.md), not its namespaced guest API.
It does not install a runtime feature or change wire/ABI contracts, Hub storage,
grants, private memory, sensors, providers, prompts, or defaults.

## Complete local example

```go
var ledger surface.BeliefLedger // zero value is usable
err := ledger.Append(surface.BeliefBatch{
    Observations: []surface.BeliefObservation{
        {ID: "a", Entity: "device:7", Predicate: "location", Value: "kitchen",
            Source: "owner:a", ObservedAt: 10},
        {ID: "b", Entity: "device:7", Predicate: "location", Value: "hall",
            Source: "owner:b", ObservedAt: 20},
    },
})
if err != nil { panic(err) }
r := ledger.Resolve("device:7", "location", 20)
// r.Abstain == surface.BeliefConflict; r.Candidates == []string{"a", "b"}
err = ledger.Append(surface.BeliefBatch{Edges: []surface.BeliefEdge{
    {From: "b", To: "a", Relation: surface.BeliefSupersedes, EffectiveAt: 30},
}})
if err != nil { panic(err) }
r = ledger.Resolve("device:7", "location", 30)
// r.Observations contains b; a and its source remain in ledger.Observations().
snapshot, err := ledger.Snapshot()
if err != nil { panic(err) }
restored, err := surface.ReloadBeliefLedger(snapshot)
if err != nil { panic(err) }
_ = restored
```

Run acceptance with:

```sh
cd sdk/surface-go
go test ./... -run TestBeliefLedger -count=1
go test ./...
```

## Preserve, resolve, abstain

Observation IDs, entity identities, predicates and attribution are exact UTF-8
bytes, case-sensitive, without normalization or alias inference. Attribution is
caller-provided, not authentication. No overwrite/delete API exists. Different
live values never select a timestamp winner. Resolve returns owned observations
for every agreeing live source, ordered by observation ID; otherwise it returns
`BeliefIdentityRequired` (empty identity), `BeliefNoEvidence`, or `BeliefConflict`
with every active candidate ID sorted by UTF-8 bytes. No verification callback
or external truth assertion occurs.

Logical time is caller-supplied `uint64`, never a wall clock. A claim is active
at/after `ObservedAt`, unless targeted by an effective `BeliefSupersedes` or
`BeliefRefutes` edge. Retirement persists even if the retiring claim is later
retired; nothing resurrects history. Edges must connect the same entity/predicate,
not precede either endpoint, and retirement edges must be acyclic. Conflict edges
are symmetric, including between equal values. Duplicate relation/pairs refuse
regardless of effective time; reversed conflicts are duplicates. Explicit edges
may be backdated relative to earlier appends: reads use the ledger's current
declared logical history, not an append-time knowledge cutoff.

## Atomic proposed-state cash-out

`Verified: &BeliefVerification{Check: "check-v1", Expected: "true"}` names a
caller-implemented deterministic check, not executable SDK code. Evaluate the
entire proposed batch state externally, then supply
`BeliefCashOut{Claim: "a", Check: "check-v1", Result: "true"}` in that batch.
The SDK compares exact nonempty bytes only; it cannot establish truth/freshness.

Every newly verified claim needs a matching passing result, even if immediately
retired. Every previously verified claim not retired anywhere in the existing
history needs a passing result unless the proposed batch explicitly retires it.
A future-effective retirement waives this proposed-history obligation too;
intermediate-time reads still honor that retirement's effective time. Conflicts
never waive obligations. Previously retired claims impose no further obligation.
Optional results for retired claims are retained but need not pass. All results
must name known verified claims and their exact check. Duplicate claim results,
unknown/unverified claims and wrong checks refuse.

Append validates graph, results and snapshot bound before replacing any state.
A `*BeliefError` exposes `Kind` and `Detail` (e.g. claim ID for missing/failed
cash-out); every refusal leaves both reads and snapshot unchanged. The ledger
copies all input/output slices and verification pointers; value copies of ledgers
are independent when appended. Do not concurrently mutate inputs during a call.
Synchronize concurrent use of the same ledger yourself.

## Inclusive bounds and density

Fixed exported `BeliefMax*` constants preserve Rust's inclusive bounds:
256 observations, 512 edges, 128 UTF-8 bytes per ID/entity/predicate/source/check,
4096 bytes per value, 1024 bytes per expected/result, 4096 cumulative results,
and 1 MiB JSON snapshot bytes including escapes and retained history. Empty
strings, invalid UTF-8 and empty mutations refuse. A batch must add a claim or
edge; result-only batches refuse. Temporary candidate/serialization/replay
allocations are bounded but these limits are not an exact heap ceiling.

`ContradictionDensity(at)` returns the exact rational `BeliefDensity{Conflicting,
Active}`: distinct active vertices with unequal same-key values or explicit live
conflicts, divided by all active vertices, including unrelated keys. Multiple
conflicts count a vertex only once. Future and retired claims are excluded from
both counts. `Per100()` presents the rational as a float; empty is 0/0, shown as 0.
This diagnostic establishes neither truth nor authority.

## Snapshot and privacy

Snapshot emits deterministic version-1 JSON batch history for identical append
order, including caller results. Reload bounds input before decoding and replays
each batch through Append. Invalid graphs or verification history return no
partial ledger. Unknown, duplicate, missing or mistyped JSON fields, malformed
Unicode and unsupported versions refuse. JSON whitespace is accepted; this is
not canonical-byte authentication. Snapshot schema follows the Rust field names
and relation names; the utility does not promise identical JSON escaping across
language encoders. Snapshots are private plaintext. Local I/O, atomic persistence
and privacy are caller responsibilities. No I/O, encryption, migration, export,
permissions or automatic integration is provided.
