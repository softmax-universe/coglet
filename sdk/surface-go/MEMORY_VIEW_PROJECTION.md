# Caller-owned witnessed/shared memory views

`ProjectMemoryView` is a pure, opt-in ADVISORY presentation projection. It is
NOT an authorization boundary. The caller must authorize ALL supplied metadata
and payloads before calling, including records the projection will exclude.
Returned IDs do not grant access or authorize private-memory reads. This helper
changes no grants and uses no persistence, network, models, clock or global state.

A record is included when the reader witnessed it (the writer always counts),
or a witness is in a current Shared group containing the reader. PerCharacter
never broadens the view. Sharing is one-hop only: seeing a record does not add
the reader to its witnesses, or transfer that knowledge into another group.
Reproject after departure with fresh current membership: own witnessed records
remain, group-only records disappear. The helper cannot retract previously
rendered text; callers own any caches and their lifecycle.

## API and bounds

```go
ids, err := surface.ProjectMemoryView(
    []surface.MemoryViewRecord{{ID: "m1", WriterID: "ann"}},
    "bob",
    []surface.MemoryViewGroup{{ID: "crew", Sharing: surface.MemoryViewShared,
        MemberIDs: []string{"ann", "bob"}}},
) // ids == []string{"m1"}
```

The import alias `surface` refers to
`github.com/softmax-universe/coglet/sdk/surface-go`. The API returns IDs only;
payload-ID correspondence and explicit composition into recall/rendering remain
caller-owned. Existing recall/rendering helpers retain their own validation and
limits. No projection automatically reads a payload or injects a prompt.

All limits are inclusive; excesses refuse, never truncate:

- 2,048 records; 64 groups.
- 64 witnesses per record INCLUDING the implicit writer. A writer may occur once
  in `WitnessIDs`. 64 other witnesses plus an unlisted writer refuses.
- 64 members per group, including unused and PerCharacter groups.
- Every reader, record, writer, witness, group and member ID must be nonempty,
  valid UTF-8, control-free (Unicode Cc), and at most 128 UTF-8 bytes.
- Duplicate record IDs, group IDs, witnesses within one record, and members
  within one group refuse. IDs may recur across different collections.
- Only `MemoryViewShared` and `MemoryViewPerCharacter` are accepted policies;
  an empty or unknown policy refuses, even for an unused group.

The complete input is validated before returning any IDs, including excluded
records. Refusal returns nil and an error, never partial results. Caller slices
are not mutated; callers must not mutate them concurrently during a call. Output
owns its slice and sorts IDs by raw UTF-8 bytes. Identity has no normalization,
trimming or case folding: `é` and `e\u0301`, and `A` and `a`, are distinct. Go
string map keys preserve that identity when joining results to payloads.

## Complete offline Ann/Bob/Cy departure example

The runnable external-package [example](memory_view_projection_example_test.go)
composes `ProjectMemoryView` -> `SelectRecall` -> `RenderReaderPerspective`
without changing those existing helpers. Every input in it is caller-authorized.
It mirrors the [Rust departure test](../memory/tests/recall.rs): Ann and Bob
witness `m1`; Cy writes `m2`; all three initially belong to Shared `crew`.

The example asserts this exact output:

```text
ann view: [m1 m2]
You gave bob the lantern and said "{ann} is kind"
lantern oil is stored in the cellar
bob view: [m1 m2]
Annie gave you the lantern and said "{ann} is kind"
lantern oil is stored in the cellar
cy view: [m2]
lantern oil is stored in the cellar
ann view: [m1]
You gave bob the lantern and said "{ann} is kind"
unchanged witnesses: [ann bob] / [cy]
```

Cy's departure loses `m1` but retains Cy's own `m2`. The remaining group loses
Cy-only `m2`. Quotes preserve references literally. No witness set is rewritten.
Replay requires only the same supplied snapshots, event time and recall seed;
there is no model or service to bring online.

## Named acceptance

```sh
cd sdk/surface-go
go test -run '^TestMemoryViewProjection' -v
go test -run '^ExampleProjectMemoryView$' -v
go test ./...
go test -race ./...
```

The seven `TestMemoryViewProjection` tests cover Shared departure and immutability,
PerCharacter/writer inclusion, multiple groups/no transfer, raw Unicode identity
and ordering, malformed/duplicate excluded input, inclusive bounds and refusals,
and offline projection/recall/rendering replay. This bounded SDK phase does not
close the broader [memory recall idea](../../docs/ideas/memory-recall-and-forgetting.md).
