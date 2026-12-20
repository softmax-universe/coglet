# Offline last-seen replay

From the repository root:

```sh
cargo run --locked -p coglet-surface-rust --example last_seen_replay -- sdk/surface-rust/tests/fixtures/last_seen_replay.jsonl
cargo test --locked -p coglet-surface-rust --test last_seen_replay_cli --test last_seen
```

The example takes exactly one local JSONL file path. It starts with an empty
`LastSeenTable` and invokes its public `look` for each record. It never observes
live state, calls a provider, renders prose, restores history, or supplies prompts.
Reader labels are caller data, not authenticated identities. Output contains the
caller's states; use only recordings you intend to export locally.

Each line must be a JSON object with exactly four required fields:
`reader` (string), `thing` (string), `state` (string or explicit null), and
`sequence` (u64). Duplicate/unknown fields, omitted null, blank lines, invalid
UTF-8, trailing JSON, and noninteger sequences are refused. LF and CRLF work;
the final newline is optional and empty input is valid. No normalization occurs.
Sequences strictly increase globally across readers, starting at any u64. The
maximum u64 is accepted but cannot be followed by another record.

Only explicit null means disappearance. Unmentioned things remain present.
First presence is silent; a changed state or disappearance emits exactly one
diff. Repeated equal state/absence is silent. Reappearance creates a new silent
baseline. Readers remain isolated. These semantics and ID/state validation are
owned by the existing table, not reimplemented by the example.

One deterministic JSON object plus newline is written after the entire recording
validates. `diffs` is in input order, with `reader`, source `sequence`, `thing`,
`was`, and nullable `now`. `snapshot` is sorted by `(reader, thing)` and includes
the latest accepted present `state` and `sequence`, including unchanged reads.
The fixture emits Alice's full-to-empty and empty-to-absent diffs; Alice's refilled
baseline and Bob's full baseline remain in the final snapshot.

Bounds (inclusive): 4 MiB input bytes; 16 KiB per line excluding LF (including CR
if present); 4096 records; JSON container depth 8; 32 MiB serialized output.
The table additionally enforces 128 UTF-8 bytes per nonempty control-free ID,
2048 bytes per state, and 4096 retained pairs. Empty states are allowed.
Input is read with a one-byte overflow sentinel; depth is checked before JSON
parsing. Work and retained output are finite under these limits. Serialized
output is buffered through a capped writer. Malformed tails produce no partial
stdout. Errors are fixed diagnostics and never include paths or input payloads.
An OS stdout write failure may still leave partially delivered bytes; validation
atomicity does not promise transactional pipes or files.

This is a bounded tool slice of the memory idea, not completion of recall,
forgetting, guest APIs, or filesystem-step visualization.
