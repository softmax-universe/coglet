# Caller-owned calibration records

`coglet_guest_rust::calibration_records::Collector` is an opt-in, in-memory,
network-free learning-loop helper for [#349](../../docs/ideas/typed-decisions-system-one.md).
It uses existing guest `LegalMenu`, `ChoiceAnswer`, `OrderedScore` and
`ScoreAnswer` types. No surface SDK, runtime, provider, storage or ABI change.

Run the complete synthetic record → join → export → import example:

```sh
cargo run --locked -p coglet-guest-rust --example calibration_records
cargo test --locked -p coglet-guest-rust --test calibration_records
cargo build --locked -p coglet-guest-rust --target wasm32-wasip1
```

Create a collector with an explicit scope and finite limits. Record answers
against caller-owned menus/scales with explicit decision ID, scope, question,
version, recording reference and state reference. Validation uses existing
selectors at threshold zero: ties, low confidence and non-argmax choices remain
valid. Candidate payloads are neither retained nor invoked. Menu order and
reported confidence are copied exactly; distributions are copied in menu order.

Join an explicit `Outcome` once, supplying a unique outcome ID, the exact
original decision ID and semantic identity, a label recording reference, a
kind-correct offered label and a boolean correctness assertion. Correctness is
caller supplied and is intentionally not inferred from prediction/label equality.
These references are opaque strings; the collector never follows them, validates
freshness, authenticates their author, or grants disclosure/execution authority.
Only pass already-authorized data. Export is always an explicit caller action.
No training, calibration statistics, prompt injection or automatic export occurs.

## Replay and refusal contract

Export returns compact deterministic UTF-8 JSON sorted by decision ID, with
`format: 1`, exact scope, and complete decision/outcome rows. Pending decisions
make the whole export fail; they are not silently dropped or labelled wrong.
This is a local SDK snapshot, not a frozen wire schema and not the existing
`tools.offline` three-field decision JSONL. Go/Swift/Python PRs 1071/1075/1072
provide that narrower bridge; this guest collector additionally owns explicit
scoped joins and strict snapshot replay as required by this slice.

Import requires the receiving collector to have recorded the original decisions
from caller-owned inputs first. It compares every decision field to that retained
provenance before importing labels. It never creates an unknown decision or
replaces any joined row, even with identical bytes. Reconstruct decisions from
recordings in a fresh collector, then import to replay the example. This prevents
self-described snapshots from silently changing original answer provenance,
without inventing cryptographic authority. Outcome labels and correctness remain
explicit caller assertions, not authenticated truth; an importer is not a trust
boundary for label authors. A subset of complete rows may be imported; export
still refuses until all retained decisions have outcomes.

Unknown, missing or duplicate object fields, partial/null records, invalid UTF-8,
malformed/trailing JSON, boolean/float/string numeric substitutes, nonfinite and
out-of-range numbers, duplicate/conflicting IDs, missing decisions, wrong kinds,
unoffered labels and scope/question/version mismatches refuse. Failed record,
join and import calls leave the entire collector unchanged, including late batch
failures. There are no mutable record accessors, ambient clocks or global state.

Limits can only be lowered: 8192 rows, 8 MiB serialized UTF-8 bytes and 1024 UTF-8
bytes per identity/reference. Existing menu labels retain their 1024-byte bound
and 2..255 entry limit. Escaping, structural JSON and outcomes count toward the
byte cap, including pending rows internally. Import checks input size before
parsing. Identities are byte exact: whitespace, case and canonically equivalent
Unicode are not normalized. Callers must explicitly change `version` when
semantics change. This does not close the broader #349 capability/provider work.
