# Caller-owned witnessed/shared memory views

`memory_view_projection::project` is an opt-in, pure ADVISORY presentation helper.
It is NOT an authorization boundary. Authorize the entire snapshot before supplying
it, including records that will be excluded and groups that will not be used.
Returned IDs do not authorize private-memory reads or grant changes. No private
storage, persistence, network, clock, model, global state or prompt injection is
involved. This is a bounded SDK slice of [idea #382](../../docs/ideas/memory-recall-and-forgetting.md),
not completion of its broader memory design.

A record belongs in a reader's view if the reader witnessed it (the writer always
counts), or a witness belongs to a current Shared group containing the reader.
PerCharacter groups never broaden the view. Sharing is one-hop only: seeing a
record does not make the reader a witness or transfer it through another group.
Membership is supplied afresh, not retained. After departure, reproject: own
witnessed records remain; group-only knowledge disappears. Previously rendered
text cannot be recalled by this helper; callers own any caches.

## API and validation

```rust
use coglet_surface_rust::memory_view_projection::{project, MemoryViewRecord};
let records = [MemoryViewRecord {
    id: "m1".into(), writer_id: "ann".into(), witness_ids: vec!["bob".into()],
}];
assert_eq!(project(&records, "bob", &[]).unwrap(), ["m1"]);
```

The complete input is validated before returning any IDs. Inclusive bounds:

- 2,048 records, 64 groups.
- 64 distinct witnesses per record, including the writer. The writer may appear
  once explicitly. 64 other witnesses plus an unlisted writer refuses.
- 64 members per group, including unused PerCharacter groups.
- Each reader, record, writer, witness, group and member ID is nonempty,
  control-free and at most 128 UTF-8 bytes. Rust strings guarantee UTF-8 validity.
- Duplicate record IDs, group IDs, witnesses within a record or members within a
  group refuse. IDs may recur across different collections.
- Identity and result sorting use raw UTF-8 without trimming, case folding or
  normalization. `é` and `e` followed by a combining acute accent are distinct.

Refusals return `Error::{Limit, InvalidId, DuplicateId}` with no partial results.
Inputs remain unchanged on success and failure. Output contains detached sorted
record IDs only; payload-ID correspondence and authorization of all payloads are
caller responsibilities. Temporary work is bounded by the collection and ID caps.

## Offline Ann/Bob/Cy departure

Run from the repository root:

```sh
cargo test --locked -p coglet-surface-rust --test memory_view_projection
cargo run --locked -p coglet-surface-rust --example memory_view_projection
cargo test --locked -p coglet-surface-rust
```

The [runnable example](examples/memory_view_projection.rs) composes projection,
existing surface `recall_selection::select_recall`, and the existing pure
`coglet_memory::recall::render` helper. The memory crate is a dev-dependency only;
no memory store is created or read, and neither recall nor rendering is changed.
This avoids copying the separate in-flight surface renderer. All metadata,
payloads and names in the example are assumed already authorized by the caller.

Before departure, Ann, Bob and Cy share `m1` (Ann/Bob witnessed the lantern gift)
and `m2` (Cy wrote the cellar observation). Bob renders `m1` as:

```text
Annie gave you the lantern and said "{ann} is kind"
```

Ann renders it as `You gave bob ...`; quoted references remain literal. After Cy
leaves, Ann and Bob retain only `m1`, and Cy retains only `m2`. No witnesses are
written back. The integration test replays this same example offline and checks
rendering, departure, deterministic replay and unchanged snapshots. Projection
is an explicit operation before recall/rendering, never an automatic prompt hook.
