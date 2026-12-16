# Caller-owned local belief ledger

`coglet_guest_rust::belief_ledger` is an opt-in in-process utility implementing
[the timed local memory SDK contract](../memory/BELIEF.md), also exposed by
[the Go Surface SDK](../surface-go/BELIEF_LEDGER.md). It is not the namespaced
memory guest API. It changes no Wasm ABI, wire contract, default, Hub storage,
authority, grant, sensor, provider or runtime installation.

```rust
use coglet_guest_rust::belief_ledger::*;
let mut ledger = Ledger::new();
ledger.append(Batch {
    observations: vec![Observation {
        id: "a".into(), entity: "device:7".into(), predicate: "location".into(),
        value: "kitchen".into(), source: "owner:a".into(), observed_at: 10,
        verified: None,
    }],
    ..Batch::default()
}).unwrap();
assert!(matches!(ledger.resolve(Some("device:7"), "location", 10),
    Resolution::Belief(_)));
let bytes = ledger.snapshot().unwrap();
assert_eq!(Ledger::reload(&bytes).unwrap(), ledger);
```

Append owns its `Batch`; immutable borrowed observations preserve all attribution.
Clones are independent. Refusal leaves the ledger, reads and snapshot unchanged.
Entity IDs and strings are exact, case-sensitive UTF-8 bytes, without alias or
normalization inference. None/empty identity returns `IdentityRequired`, absent
active evidence `NoEvidence`, and conflicting active evidence `Conflict` with
all candidate IDs sorted. Agreeing observations retain every source. A newer
timestamp never wins. Timed Supersedes/Refutes retire their target permanently
at the declared effective time, even if the retiring observation is retired.
Conflicts are symmetric and may connect equal values. All edges require the same
entity/predicate, valid endpoint time, unique relation/pair, and acyclic retirement.
Backdated appends describe current declared history, not a knowledge cutoff.

Verification names a caller-implemented check; evaluate the whole proposed state
externally and provide exact `CashOut` check/result bytes. No SDK code executes a
check or establishes truth/freshness. Every newly verified observation needs a
passing result, even when immediately retired. Existing unretired verified claims
need passing results unless explicitly retired by this batch; future retirement
also waives this full-history obligation but reads still honor its time. Conflicts
do not waive checks. Optional retired results are retained without requiring a
pass. Duplicate, unknown/unverified claim results and wrong checks refuse.

The inclusive public limits are 256 observations, 512 edges, 128 bytes per
ID/entity/predicate/source/check, 4096 per value, 1024 per expected/result, 4096
cumulative results and 1 MiB serialized JSON history. Empty/result-only mutations
refuse. Temporary serialization/replay/candidate allocations are bounded, not an
exact heap ceiling. Density counts each conflicting active vertex once over all
active vertices; `Density` is rational, `per_100` only its floating presentation.
Neither diagnostic nor attribution grants authority.

Snapshot is deterministic version-1 JSON batch history including caller results.
Reload bounds input before decoding and replays each transaction. Unknown,
duplicate, missing (including nullable `verified`) or mistyped fields, malformed
Unicode, invalid graphs and invalid cash-out history refuse without partial state.
Whitespace is accepted; this is not canonical-byte authentication. Snapshots are
private plaintext. Local I/O, privacy and atomic persistence belong to the caller;
there is no I/O, encryption, export, migration or automatic integration here.

Acceptance:

```sh
cargo test --locked -p coglet-guest-rust --test belief_ledger
cargo build --locked -p coglet-guest-rust --target wasm32-wasip1
python3 scripts/check_structure.py
```
