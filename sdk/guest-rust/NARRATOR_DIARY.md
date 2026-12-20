# Caller-owned completed-run diary

`coglet_guest_rust::narrator_diary` is an opt-in, in-memory utility for caller
summaries of already completed runs. It does not narrate with a model, collect a
transcript, use a host, acquire private exports, grant authority, perform IO, read
a clock or automatically inject context. It implements only the bounded local
recorded-input component of idea #328, not the full narrator/compaction design.
Public types are independent of the Surface SDK. There is no new wire/ABI format.

Run the public example from the repository root:

```
cargo run --locked -p coglet-guest-rust --example narrator_diary
```

## Append and select

Start with `NarratorDiary::new()`. `append(&CompletedRun)` copies a complete run
only after validation. Supply `source_id`, `run_id`, `sequence` and `summary`.
Sequence is exactly the next zero-based append index; gaps, ties, descending
values and overflow refuse. `(source_id, run_id)` must never repeat in the diary.
IDs are exact UTF-8, without normalization; the same run ID in another source is
distinct. Caller identities and summaries are claims, not proof of execution or
permission. No transcript is acquired or inferred from a summary.

`freeze(start..end, max_bytes)` selects exactly that half-open range, oldest-first,
with no partial runs. Cursors must be ordered and in `0..=len()`. Empty ranges are
valid at any available cursor. `max_bytes` counts the complete canonical selected
bytes, including metadata and framing; even an empty range requires framing.
There is no tail clamping, eviction, silent truncation or hidden selection.

The selected `FrozenRange` owns its entries. Keep its `to_bytes()` and `digest()`
explicitly as a recorded input boundary. Later appends cannot alter it. `replay`
compares precisely that range against the supplied diary and returns an owned
selection only on exact equality; missing or changed selected identity, ordering
or summary refuses. It never consults the recent tail. Changes outside the named
range do not affect replay. A frozen selection remains independently readable
without the diary; replay verification against a diary still requires the range.

## Bounds and atomic refusal

All sizes count UTF-8 bytes, not characters. Maximums are exported constants:
4096 entries, 128 bytes per source/run ID, 64 KiB per summary, and 16 MiB combined
source + run + summary payload. IDs are nonempty and exclude Unicode Cc controls.
Summaries may be empty or multiline; only LF and TAB controls are allowed. Rust
strings are valid UTF-8; byte restores reject invalid UTF-8. No normalization or
instruction filtering is attempted.

The diary is append-only and bounded; at capacity the caller must deliberately
start another diary. Appends and restores refuse atomically, with typed `Error`
values and no partial output or retained mutation. Owned entry/byte outputs cannot
edit the diary. Callers serialize concurrent mutation and own storage, retention
and the additional memory consumed by multiple snapshots.

## Deterministic restore and transcript precedence

`NarratorDiary::to_bytes()` emits UTF-8 JSON with a single `entries` field.
`FrozenRange::to_bytes()` emits `start,end,entries` in that order. Entry fields are
`source_id,run_id,sequence,summary` in that order. Encoding is `serde_json` compact
JSON with literal UTF-8, exact unsigned integers, no final LF and no extra spaces.
Restore accepts only these exact canonical encodings and revalidates all semantic
bounds. Unknown/duplicate fields, alternate field order/escaping/whitespace,
invalid text, gaps and duplicate identity refuse. `MAX_INPUT_BYTES` (97 MiB) is
checked before parsing: sixfold maximum JSON string escaping of the payload plus
1 MiB bounded framing. This cap bounds untrusted input work as well as output;
valid payload limits are much smaller. No bytes are read from storage internally.

`FrozenRange::digest()` is SHA-256 of exactly its canonical bytes. It detects
accidental drift; anyone can recompute it. It is not authentication, provenance,
safety or a grant. Retain/compare trusted expected bytes or digests yourself when
restoring externally stored selections. Restore alone cannot detect a malicious
rewriter who changes both a record and its claimed digest.

`TRANSCRIPT_PRECEDENCE` states that where a summary and this agent's own transcript
disagree about what the agent did, the transcript is authoritative. Keep the
transcript as a separate authoritative caller-owned channel; no prompt is built,
claims merged, or downstream model behavior guaranteed by this utility.
