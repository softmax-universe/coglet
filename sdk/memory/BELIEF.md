# Local belief ledger

`coglet_memory::belief` is an independent, opt-in, in-process SDK API. It does not
change the corpus scorer, index, diary, Hub storage, grants, runtime, or defaults.
Run the complete example with:

```sh
cargo run --locked -p coglet-memory --example belief
cargo test --locked -p coglet-memory --test belief
```

## Preserve, then resolve

`Ledger::append(Batch)` preserves immutable `Observation` records (ID, exact entity
ID, predicate, value, stable source ID, logical observation time, optional caller
verification) and explicit `Edge` records. There is no overwrite/delete API. IDs
are opaque, case-sensitive strings. Attribution is caller-provided, not SDK
authentication. Neither text matching nor recency infers an entity or winner.

`resolve(Some(entity), predicate, at)` requires the caller's exact entity identity
and logical time. `None` or an empty identity returns typed `IdentityRequired`;
no matching active evidence returns `NoEvidence`. Different live values for one
entity/predicate, or an explicit live `Conflicts` edge (even between equal values),
return `Conflict` with sorted candidate IDs. Otherwise `Belief` retains every live
agreeing observation and its source. Human-name collisions must be disambiguated
by the embedding caller into stable entity IDs, not guessed by this library.

An observation is active once `observed_at <= at` unless the target of a
`Supersedes` or `Refutes` edge with `effective_at <= at`. Edges must connect the
same entity/predicate, cannot precede either endpoint, and retirement edges must
be acyclic. Conflict edges are symmetric; reverse duplicates are refused. Each
relation/pair may appear only once regardless of timestamp. Retirement persists
even if the retiring observation is later retired; it does not resurrect history.
An explicit edge may be backdated relative to earlier appends: reads are as of the
current ledger's declared logical history, not an append-time knowledge cutoff.
No observation or attribution is removed when retired.

## Proposed-state cash-out contract

A `Verification { check, expected }` names a deterministic check implemented by
the embedding caller; `expected` and each `CashOut.result` are exact nonempty
strings. Evaluate against the entire proposed batch state before calling append.
The SDK compares supplied bytes only. It never executes code, SQL, sensor pulls,
provider calls, or callbacks; it cannot establish the truth or freshness of a
caller's result. This is not implied real-world sensor verification.

Every new verified claim requires a matching check/result in that same batch,
even if immediately retired. Each previously verified claim not already retired
in the ledger's full declared history also requires a passing result unless the
proposed batch explicitly supersedes/refutes it. Merely adding a conflict edge
cannot waive this obligation. A future-dated explicit retirement waives the
proposed-state obligation too: cash-out validation is of the full proposed
history, not a guarantee that every intermediate time passes. Reads still honor
that edge's effective time. Previously retired verified claims impose no further
result obligation. Results must name known verified claims and their exact check;
duplicate claim results refuse. Optional results for retired claims are retained
as evidence but need not pass, since explicit retirement is the exception.

Append validates the whole candidate graph and results before swapping state.
Any invalid/duplicate/missing endpoint, cycle, failed/missing required cash-out,
or exceeded bound leaves the ledger and snapshot unchanged. The full accepted
batch history, including caller result evidence, is retained and replayed.

## Bounds and diagnostics

All byte limits are UTF-8 byte counts, inclusive and never silently truncated:
256 observations, 512 edges, 128 bytes per ID/entity/predicate/source/check,
4096 bytes per observation value, 1024 bytes per expected/result string, 4096
cumulative result entries, and 1 MiB total JSON snapshot bytes (including escapes,
metadata and history). Empty mutations refuse. A batch must add an observation
or edge, bounding the batch count by observations + edges. Limits are fixed public
constants. Payload/snapshot limits are not an exact resident-heap ceiling;
serialization/replay and candidate copies allocate bounded temporary memory.

`contradiction_density(at)` counts distinct conflicting active observations over
all active observations at that logical time. A claim with multiple conflicts
counts once. Unequal same-entity/predicate values count without needing an explicit
edge. Unrelated entities/predicates are included in the denominator but are not
inferred to conflict. Retired/future observations are excluded from both counts.
`Density { conflicting, active }` is the exact deterministic rational diagnostic;
`per_100()` is its floating presentation. Empty ledger is `0/0`, displayed as zero.
This diagnostic does not itself verify truth, infer aliases, or grant authority.

## Persistence and privacy

`snapshot()` emits version-1 JSON batch history, deterministic for identical
accepted append order. `reload(bytes)` bounds input before decode and replays
every batch through normal validation; corrupt/unknown fields, unsupported
versions, invalid graphs and invalid verification history refuse without returning
partial state. Round-trip ledger, reads, density, and snapshot bytes are equal.
Reload accepts JSON whitespace: it is not a canonical-byte authentication API.
Snapshots are private plaintext; caller-owned local I/O must preserve privacy and
atomic persistence. No export, Hub integration, schema migration, permissions,
encryption, or automatic runtime installation is provided.
