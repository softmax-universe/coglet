# Caller-owned narrator diary and frozen replay

Opt in with `from coglet_surface.narrator_diary import Diary, Entry,
select_context`. The module does not change package-root exports or defaults.
This is a local recorded-input utility for idea #328, not a narrator coglet,
model invocation, live-router integration, or completion of the broader idea.
No provider/network/storage calls, ambient memory reads, grants, prompt injection,
wire/ABI changes, or dependencies are introduced. Only pass already-authorized
caller-owned records. The library cannot verify the truth or authorization of a
recorded claim.

## Public API

- `Entry(run_id, sequence, text)` is one whole completed run. It is immutable.
  IDs are exact nonempty UTF-8 strings of at most 128 bytes without Unicode Cc
  controls; no normalization. Text may be empty but must be valid UTF-8 and at
  most 1 MiB. IDs and text are retained separately, never silently replaced.
- `Diary(max_entries, max_bytes, max_recorded_runs=8192)` starts empty at sequence
  zero. All limits are positive, finite integers (not bools). At most 8192
  entries/recorded IDs and 16 MiB retained payload bytes are supported.
- `next_diary = diary.append(entry)` accepts only the exact next sequence, with
  a never-accepted ID. Gaps, ties, descending order, and duplicate IDs fail.
  There is no timestamp tie-breaking: caller sequence is the total order.
  Oldest whole runs are evicted until both retained limits fit. An entry too
  large for the byte budget is refused, not partially stored or truncated.
  Evicted IDs remain reserved up to `max_recorded_runs`; provenance exhaustion
  refuses all new appends, rather than silently permitting ID reuse. For longer
  lifetimes the caller must deliberately create a new diary namespace.
- `diary.entries`, `first_sequence`, and `next_sequence` expose retained order
  and the valid cursor interval. Sequence values and cursors are unsigned 64-bit;
  append refuses overflow rather than wrapping.
- `frozen = diary.freeze(start, stop, max_bytes=...)` copies a half-open selection
  of whole entries. Both cursors must lie in the retained interval, inclusive of
  the next cursor. Reversed, evicted and future ranges fail. Empty ranges are
  valid within that interval, including the initial `[0, 0)`. Output limits are
  explicit integers in `0..16 MiB`. FrozenRange also validates reconstructed
  tuples for contiguous sequence, unique IDs and global entry/byte bounds.
- `select_context(frozen, transcript_tuple, max_bytes=...)` returns a `Context`
  containing distinct `diary` metadata and authoritative `transcript` channels,
  plus a descriptive transcript-precedence rule. It never merges or resolves
  claims, builds a prompt, or sends anything. At most 8192 transcript chunks and
  a combined 16 MiB payload are supported. Each chunk is valid UTF-8. This
  separation preserves transcript authority; actual consumers must honor it.

Byte budgets count UTF-8 ID plus diary text plus (for context) transcript text;
fixed object/framing overhead is not counted. Finite cardinality and ID limits
also bound provenance and framing overhead. There is no byte slicing inside a
Unicode code point, text, or run. Invalid types raise TypeError; invalid values,
limits, duplicate provenance or unavailable cursors raise ValueError. Validation
and immutable operations leave caller values unchanged on success and refusal.

A FrozenRange is self-contained: retain it explicitly as the replay boundary.
Appending later runs or evicting their predecessors cannot change that value.
Re-running `freeze` on a later diary is a new selection, not replay of an old
range. There is no hidden persistence or ambient replay history. Callers own any
serialization, retention and disposal policy. Many retained immutable versions
or snapshots consume caller-controlled memory independently of a single diary's
limits.

## Executable example with run_compaction

From the repository root:

```
PYTHONPATH=sdk/surface-python python3 sdk/surface-python/examples/narrator_diary.py
python3 -m unittest discover -s sdk/surface-python/tests -p 'test_narrator_diary.py' -v
uv run --project sdk/surface-python --locked pytest sdk/surface-python/tests -q
python3 scripts/check_structure.py
```

The example selects a transcript suffix with the existing `run_compaction`
whole-run selector, then explicitly selects separate advisory diary context. It
checks replay after subsequent appends and eviction. No run_compaction changes
or automatic relationship between its opaque batch sequence and diary sequence
are assumed; the caller supplies the mapping from runs to transcript batches.
