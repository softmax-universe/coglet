# Caller-owned local belief ledger

`BeliefLedger` is an opt-in, in-process value utility in `CogletSurface`, matching
the bounded timed contract in [Rust BELIEF.md](../memory/BELIEF.md). It is unrelated
to the existing Surface operation ledger. It installs no runtime integration,
prompt injection, Hub storage, namespace, grants, sensors, callbacks, or provider.
Attribution and results are caller assertions, not authentication or external truth.

## Preserve, resolve, abstain

```swift
var ledger = BeliefLedger()
try ledger.append(.init(observations: [
    .init(id: "a", entity: "device:7", predicate: "location", value: "kitchen",
          source: "caller:one", observedAt: 10),
    .init(id: "b", entity: "device:7", predicate: "location", value: "hall",
          source: "caller:two", observedAt: 20)
]))
let unresolved = ledger.resolve(entity: "device:7", predicate: "location", at: 20)
// .abstain(.conflict(["a", "b"])); timestamps never select a winner.
try ledger.append(.init(edges: [
    .init(from: "b", to: "a", relation: .supersedes, effectiveAt: 30)
]))
let resolved = ledger.resolve(entity: "device:7", predicate: "location", at: 30)
// .belief([observation b]); both original sources remain in ledger.observations.
let bytes = try ledger.snapshot()
let restored = try BeliefLedger.reload(bytes)
```

All records, arrays, and ledger copies are values; observations/edges are immutable
and there is no overwrite/delete API. String identities, values, check names, and
results compare exact UTF-8 bytes, not Swift canonical equivalence, case folding,
name matching, or trimming. Candidate IDs sort lexicographically by UTF-8 bytes.
Missing/empty identity yields `.identityRequired`; no active evidence yields
`.noEvidence`. All agreeing active sources are returned. Distinct values or an
explicit active `.conflicts` edge (even equal values) yield `.conflict` with every
active candidate ID. Callers must disambiguate human-name collisions themselves.

An observation is active at `observedAt <= at` unless targeted by `.supersedes` or
`.refutes` at `effectiveAt <= at`. Retirement survives retirement of its source;
history never resurrects. Edges must join the same exact entity/predicate, cannot
precede either endpoint, and retirement edges must be acyclic. Conflict edges are
symmetric. A relation/pair cannot repeat at another timestamp. Backdated edge
appends are allowed: reads describe current declared history, not what was known
at append time. Logical time is explicit UInt64, never wall-clock time.

## Atomic proposed-state cash-out

Optional `Verification(check:expected:)` names a deterministic check implemented
elsewhere by the embedding caller. Supply `CashOut(claim:check:result:)` after
evaluating the entire proposed batch state. The ledger compares nonempty bytes
only; it cannot establish truth, freshness, permissions, or real sensor evidence.

Every new verified claim needs a passing result in the same batch, even when
immediately retired. Each existing verified claim not already retired in full
history needs a passing result unless the proposed batch explicitly retires it.
Future-dated retirement also exempts this full-history obligation; intermediate
reads still honor its effective time. Conflict edges do not exempt a claim.
Optional results for retired claims must name the correct check but need not pass.
Unknown/unverified claims, wrong checks, and duplicate claim results refuse.

Append validates a candidate copy, graph, results, and serialized size before one
state swap. Every refusal leaves reads and snapshot bytes unchanged. No callback
runs inside the transaction. Accepted batch/result history is retained for replay.

## Fixed inclusive bounds

Public constants bound 256 observations, 512 edges, 128 UTF-8 bytes per
ID/entity/predicate/source/check, 4096 bytes per value, 1024 bytes per expected or
result string, 4096 cumulative result entries, and 1 MiB JSON snapshot bytes.
Empty mutations refuse: each batch must add at least one observation or edge, so
there are at most 768 batches. Nothing truncates. These are payload limits, not an
exact heap ceiling; candidate copying, encoding, and replay allocate temporary
memory. Caller-supplied arrays already exist before append is called.

`contradictionDensity(at:)` returns exact integer `conflicting`/`active` counts and
floating `per100`. It counts distinct conflicting active vertices, not edges;
multiple conflicts count a vertex once. Unrelated entities/predicates remain in
the denominator, not the numerator. Future/retired observations are excluded.
Empty is 0/0, displayed as zero. This is a diagnostic, not verification/authority.

## Versioned local persistence

`snapshot()` produces deterministic version-1 JSON for identical accepted append
order. `reload(Data)` bounds bytes before parsing, refuses unknown/duplicate fields,
unsupported versions and malformed scalar types, then replays every batch through
normal validation. Invalid graphs or corrupt result history never return partial
state. Whitespace is accepted. This local JSON is not a frozen wire/ABI contract
or canonical-byte authentication format; Swift and Rust need not emit identical
object key order. Coherently edited valid histories are not detectable as forgery.
Snapshots are private plaintext; callers own local I/O, privacy, and atomic durable
persistence. There is no automatic export, migration, encryption, or installation.

This is only the bounded SDK slice of the [source idea](../../docs/ideas/discern-preserve-at-write-and-belief-ledgers.md),
not its proposed Hub/security model.

## Acceptance

Run:

```sh
swift test --package-path sdk/surface-swift --filter BeliefLedgerTests
swift test --package-path sdk/surface-swift
```

`testPreserveResolveAndAbstain`, `testAtomicCashOutAndGraphRefusals`, and
`testDensityBoundsAndSnapshotReplay` cover source retention, exact UTF-8 identity,
explicit time/retirement, atomic graph/result refusals and retirement exceptions,
Rust density vectors, inclusive bounds, value isolation, deterministic round-trip,
and corrupt replay rejection. These are offline local utility tests.
