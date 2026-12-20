# Caller-owned witnessed/shared memory views

`MemoryViewProjection` is an opt-in, pure ADVISORY presentation helper. It does
not authorize memory access. Authorize the **entire** snapshot before supplying
it, including records that the projection will exclude. Do not use this helper
to read private memory or interpret a returned ID as a grant. No grants, private
storage, providers, persistence or automatic prompt injection are changed.

A record belongs in the reader's presentation view if the reader witnessed it
(the writer always counts), or a witness is a current member of a Shared group
that also contains the reader. PerCharacter groups never broaden the view.
This is not transitive: a group-only reader never becomes a witness, even when
that reader belongs to another Shared group. Membership is a fresh snapshot,
not a retained cache. After departure, reproject: own witnessed records remain;
group-only knowledge disappears. Previously rendered text cannot be recalled
by this helper; managing any caller caches is the caller's responsibility.

## Ann, Bob and Cy, offline

This example ports the departure case from Rust's `sdk/memory/tests/recall.rs`.
The named executable test `testOfflineProjectionRecallAndRendering` also checks
the rendering and departure results. All metadata, payloads and names below are
assumed already authorized by the caller.

```swift
import CogletSurface

let metadata = [
    MemoryViewRecord(id: "m1", writerID: "ann", witnessIDs: ["ann", "bob"]),
    MemoryViewRecord(id: "m2", writerID: "cy", witnessIDs: ["cy"])
]
let payloads = [
    RecallRecord(id: "m1",
        text: "{ann} gave {bob} the lantern and said \"{ann} is kind\"",
        lastUsedMS: 0, stabilityMS: 1, pinned: true),
    RecallRecord(id: "m2", text: "lantern oil is stored in the cellar",
        lastUsedMS: 0, stabilityMS: 1, pinned: true)
]
let crew = MemoryViewGroup(id: "crew", sharing: .shared,
                           memberIDs: ["ann", "bob", "cy"])
let visible = try MemoryViewProjection.project(
    records: metadata, readerID: "bob", groups: [crew]) // ["m1", "m2"]
// Use byte keys: Swift String equality normalizes canonically equivalent IDs.
let keys = Set(visible.map { Array($0.utf8) })
let hits = try RecallSelection.select(
    payloads.filter { keys.contains(Array($0.id.utf8)) },
    query: RecallQuery(text: "lantern", nowMS: 0, seed: 1))
let rendered = try hits.map {
    try ReaderPerspective.render(text: $0.record.text, reader: "bob",
        names: [.init(id: "ann", displayName: "Annie")])
}
// rendered[0]: Annie gave you the lantern and said "{ann} is kind"
// Quotes preserve references literally. Rendering as ann starts "You gave bob".

let afterDeparture = MemoryViewGroup(id: "crew", sharing: .shared,
                                     memberIDs: ["ann", "bob"])
let cyView = try MemoryViewProjection.project(
    records: metadata, readerID: "cy", groups: [afterDeparture]) // ["m2"]
let annView = try MemoryViewProjection.project(
    records: metadata, readerID: "ann", groups: [afterDeparture]) // ["m1"]
// metadata and original witnesses are unchanged. Nothing is written back.
```

Payload-ID correspondence is caller-owned: projection returns only sorted IDs,
not a memory lookup facility. RecallSelection and ReaderPerspective remain
separate explicit operations with their own validation/bounds. Retain authorized
inputs and replay them offline; no clock or model is consulted.

## Validation contract

All limits are inclusive. The complete snapshot is validated before any IDs are
returned, even if the reader would see nothing:

- 2,048 records and 64 groups.
- 64 distinct witnesses per record, **including the writer**. The writer may be
  listed once explicitly; 64 other witnesses plus an unlisted writer refuses.
- 64 members per group, regardless of sharing policy or reader membership.
- Each ID (reader, record, writer, witness, group, member) is nonempty, at most
  128 UTF-8 bytes, and contains no Unicode control scalar.
- Duplicate record IDs, group IDs, witnesses within a record, or members within
  a group refuse. IDs can recur across different collections.
- Identity and result order use raw UTF-8 bytes, without case folding or Unicode
  normalization. Composed and decomposed spellings can be distinct IDs. Use byte
  keys when joining projected IDs to payloads; a Swift `Set<String>` would merge
  canonically equivalent spellings.

Refusals throw `MemoryViewProjectionError`; no partial output, mutation or retained
state occurs. This bounded SDK phase does not close the broader [memory recall
and forgetting idea](../../docs/ideas/memory-recall-and-forgetting.md).

Run the seven named acceptance tests with:

```sh
cd sdk/surface-swift
swift test --filter MemoryViewProjectionTests
swift test
```
