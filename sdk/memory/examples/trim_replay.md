# Offline trim replay (observe mode)

Run from the repository root:

    cargo run --locked -p coglet-memory --example trim_replay -- sdk/memory/tests/fixtures/trim_replay.json

The command reads one caller-exported JSON file and prints what each candidate
`TrimConfig` would do to the same tool-output trace, as one compact JSON report
plus newline. It calls `coglet_memory::context::trim::trim_conservative_after`.
It never applies a trim, writes the input, reads history or contacts a service.
It does not export traces; the caller supplies the sizes and digests.

## Request version 1

Every field is required and only named JSON objects are accepted. See the
[fixture](../tests/fixtures/trim_replay.json).

- `version`: integer `1`.
- `prefix_cut_bytes`: warm-prefix cut; `0` protects no prefix.
- `entries`: at most 2,048 objects in timeline order with the `TrimEntry` fields
  `id` (unique), `tool`, `args_sha256`, `output_sha256` (64 lowercase hex
  characters), `output_bytes`, `seq`, `pinned`, `result_ids` and `trimmed`.
  There are at most 8,192 `result_ids` across all entries, and the sum of
  `output_bytes` must fit in 64 bits.
- `candidates`: 1 to 8 objects with a unique `name`, `keep_recent` (at most
  2,048) and `fold_tools` (at most 64, no repeats).

Names and tool ids are 1 to 128 bytes without control characters. Input is
capped at 4 MiB and output at 8 MiB. Unknown fields, duplicate keys, trailing
input and anything outside these bounds refuse the whole request: the command
exits nonzero with empty stdout and only `trim replay refused` on stderr.

## Report

`candidates` follows request order. Each row has `name`, `bytes_before`,
`bytes_after`, `trimmed` (entry ids in input order under `duplicate`,
`superseded` and `folded`) and `rendering`, the canonical text from
`TrimOutcome::render`. The rendering is printed whole because `coglet-memory`
has no hash dependency; hash it outside to compare runs by digest. Byte counts
are those of the declared sizes and stub lines, not measured token savings.

Acceptance:

    cargo test --locked -p coglet-memory --test trim_replay_cli
