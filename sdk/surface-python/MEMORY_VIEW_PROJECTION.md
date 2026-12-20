# Caller-owned witnessed/shared memory views

`coglet_surface.memory_view_projection` is an opt-in pure ADVISORY presentation
projection, not an authorization boundary. The caller must authorize ALL supplied
metadata, payloads and name bindings before calling, including records that will
be excluded. A returned ID is not a grant or permission to read private memory.
There are no private-memory reads, grant changes, persistence, network, models,
clocks, global state or automatic prompt injection. Shared package exports and
existing recall/rendering helpers are unchanged.

## Semantics

`project_memory_view(records, reader_id, groups=...)` returns an immutable tuple
of record IDs in ascending raw UTF-8 byte order. A record appears if:

- the reader witnessed it (the writer always counts as a witness), or
- an actual witness belongs to a current Shared group containing the reader.

PerCharacter groups never broaden the view. Sharing is one-hop, not transitive:
Ann's record can appear for Bob in group Ann/Bob, but Bob's group Bob/Cy cannot
then give it to Cy. Presentation never adds witnesses or transfers witness sets.
Supply current membership on every call. Reproject after departure: own witnessed
records remain, group-only knowledge disappears unless an independent current
Shared group still supplies it. No membership or view is retained. Previously
rendered text cannot be recalled by this helper; invalidating caller caches is
the caller's responsibility.

## Example and executable verification

The complete [Ann/Bob/Cy departure example](examples/memory_view_departure.py)
composes projection, `select_recall` and `reader_perspective.render` explicitly,
using only already-authorized caller snapshots. It ports the shared/departure
case in `sdk/memory/tests/recall.rs` and the Swift MemoryViewProjection semantics.
Run from `sdk/surface-python`:

```sh
uv sync --frozen
. .venv/bin/activate
python3 examples/memory_view_departure.py
python3 -m unittest discover -s tests -p test_memory_view_projection.py -v
python3 -m unittest discover -s tests
python3 -m pytest tests
```

Before departure each reader sees both lantern records. Ann sees `You gave bob`;
Bob sees `Annie gave you`; the quoted `"{ann} is kind"` remains literal. After Cy
leaves, Cy sees only the cellar record Cy wrote; Ann and Bob retain only the gift
record they witnessed. The example asserts exact results and offline replay.
`test_offline_projection_recall_rendering_example` exercises the same complete
example with socket creation disabled. Projection returns IDs only, so payload
correspondence and any join are caller-owned, not a lookup facility. Recall and
rendering keep their own validation, bounds and explicit invocation.

```python
from coglet_surface.memory_view_projection import (
    MemoryViewRecord, MemoryViewGroup, MemoryViewSharing, project_memory_view,
)

records = [MemoryViewRecord('gift', 'ann', ['bob'])]
groups = [MemoryViewGroup('crew', MemoryViewSharing.SHARED, ['ann', 'bob', 'cy'])]
assert project_memory_view(records, 'cy', groups=groups) == ('gift',)
assert project_memory_view(records, 'cy', groups=[]) == ()
assert records[0].witness_ids == ['bob']  # no transfer to Cy
```

## Whole-input validation

Every bound is fixed and inclusive; excess or malformed input raises ValueError
without returning partial results or changing caller data. All input is validated,
including excluded records, unused groups and PerCharacter members:

- At most 2048 records, 64 groups, 64 members per group.
- At most 64 effective witnesses per record, INCLUDING writer. The writer may
  appear once explicitly. 64 other witnesses plus an unlisted writer refuses.
- Every ID (reader, record, writer, witness, group, member) is a plain nonempty
  `str`, at most 128 UTF-8 bytes, with no C0/C1 controls or unpaired surrogates.
  Whitespace other than controls is not trimmed. IDs are never normalized or
  case-folded: `é` and `e\u0301`, `Ann` and `ann` remain distinct. Python string
  equality preserves these raw identities; output explicitly sorts UTF-8 bytes.
- Duplicate record IDs, group IDs, witnesses within a record, or members within a
  group refuse. IDs may recur across separate collections.
- Records/groups must be exact `MemoryViewRecord`/`MemoryViewGroup` values,
  sharing an exact `MemoryViewSharing.SHARED` or `.PER_CHARACTER` Enum value.
  Collections must be plain list/tuple, never sets, dicts, strings, iterators or
  subclasses. No coercion is done. Numeric and bool IDs, policies and collections
  refuse; there are no caller-configurable numeric bounds accepting bool-as-int.

Frozen metadata containers can contain caller-owned lists. Calls never modify
those lists; callers must serialize concurrent access themselves. The result
contains IDs only (at most 2048 × 128 UTF-8 bytes). Work and temporary sets are
bounded by the finite collection limits. This does not implement authorization,
retention, forgetting, group history, private storage or the entire #382 idea.
