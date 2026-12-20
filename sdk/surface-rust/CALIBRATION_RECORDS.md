# Caller-owned calibration records

`calibration_records::Collector` is an opt-in, bounded, offline SDK utility for
already-authorized recorded Choice/Score answers. It never calls a provider,
reads a journal, invokes a candidate, trains, computes correctness, writes a
file, injects prompts, or grants runtime authority. Caller authorization,
freshness, legality and effect checks remain independent.

Run the complete synthetic example from the repository root:

```sh
cargo run --locked -p coglet-surface-rust --example calibration_records
cargo test --locked -p coglet-surface-rust --test calibration_records
```

Create a collector for an exact scope and a capacity of 1..8192 decisions. Supply
an explicit decision ID, `Identity { scope, question, version }`, opaque source
reference, original menu/scale, and the existing `ChoiceAnswer`/`ScoreAnswer` to
`record_choice`/`record_score`. A decision ID identifies one answered question,
not an entire multi-question call. Use a new version when semantics or menu order
change; the utility cannot infer that a caller reused a semantic name incorrectly.

Validation uses the existing selectors at threshold zero. Non-argmax selections,
ties, and zero confidence remain valid; reported confidence is not replaced by a
distribution maximum. Candidate payloads are not retained or serialized. The
collector owns immutable copies of ordered labels, selected label, sorted full
distribution, reported confidence, identity, and source reference.

`join` requires the exact decision ID and identity plus an explicit unique
outcome ID, source reference, and `Label::Choice` or `Label::Score`. Labels must
belong to the original menu/scale. It never infers correctness from predictions.
Duplicate decisions/outcomes (even identical repeats), missing decisions,
cross-scope/question/version joins and wrong-kind labels are refused.

`export` returns deterministic UTF-8 JSON bytes, sorted by decision ID, only when
all rows have outcomes. The caller handles storage and any downstream use.
`import` atomically appends complete rows from this exact canonical format. It
rejects unknown/missing fields, duplicate keys/IDs, partial rows, invalid UTF-8,
wrong types (including booleans as numbers), nonfinite/out-of-range numbers,
invalid distributions, altered internal relationships, conflicts, alternate
encodings and trailing whitespace. Imported source references are opaque data,
not authority. There is no signature or external trust source: a coherent edited
record imported into an empty collector cannot be distinguished from genuine
caller input. Callers retain provenance authentication and truth checking.

All identities, decision/outcome IDs and source references are 1..256 UTF-8
bytes, with no trimming or Unicode normalization. Labels follow the existing
2..255 labels / 1..1024 UTF-8 bytes SDK limits. Retained canonical document bytes
(including pending rows) and imports are capped at 8 MiB. Capacity includes
pending rows. Every failure preserves existing state; export never emits a
partial document. No persistence, eviction or automatic export occurs.

The Go/Swift/Python collectors in PRs 1071/1075/1072 produce the existing
confidence-only offline JSONL. This Rust local provenance format is deliberately
not that CLI format: it also retains scope/version, original prediction and an
explicit typed observed label for strict replay. It introduces no wire protocol
or ABI contract and leaves existing decision type identities unchanged.
