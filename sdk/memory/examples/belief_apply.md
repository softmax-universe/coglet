# Apply caller-recorded belief transactions offline

From the repository root:

```sh
cargo run --locked -p coglet-memory --example belief_apply -- sdk/memory/tests/fixtures/belief_apply.json
cargo test --locked -p coglet-memory --test belief_apply_cli
```

This example reads one caller-owned JSON file and writes one deterministic JSON
report to stdout. It never edits the input or any snapshot file. Redirect stdout
if a separate report is wanted; the caller owns persistence. Do not redirect over
the input file (the shell would truncate it before the example starts).

This is an offline transaction applicator for `coglet_memory::belief`'s timed
ledger, not the namespaced ledger or the scheduled Go read-only auditor. It
neither contacts providers nor executes checks, sensors, actions or shell commands.
A matching cash-out is only a caller-recorded string, not sensor verification.
The broader Hub-memory proposal is not implemented by this example.

## Input

All top-level fields are required; unknown fields are rejected:

- `snapshot`: a JSON string containing a timed-ledger version-1 snapshot, as
  returned by `Ledger::snapshot`. Keeping it a string delegates bounded decoding
  and replay to `Ledger::reload`, without introducing a second snapshot schema.
- `batches`: an ordered array of the SDK's `Batch` values (`observations`,
  `edges`, `cash_out`). An empty array is a read/normalize operation. Each batch
  itself must contain a mutation, following `Ledger::append`'s existing rules.
- `queries`: ordered objects with `entity` (exact string or null), `predicate`
  and `at` (unsigned logical time). Null identity explicitly abstains. Query
  strings must be nonempty and at most 128 UTF-8 bytes. No inferred aliases.
- `density_at`: unsigned logical time for the final ledger's density diagnostic.

See the runnable [fixture](../tests/fixtures/belief_apply.json). The existing
snapshot and batch serde contracts are unchanged. In particular nullable
`verified` and `entity` retain serde's existing missing/nullable behavior; use
explicit null to document missing identity or verification.

Logical time is caller-supplied, not a wall clock. Batches are applied in array
order, not reordered by observation time. A newer timestamp alone never wins.
Explicit `Supersedes` or `Refutes` edges retire evidence at their effective time,
without deleting either source. A live verified claim requires its matching
cash-out on each append unless explicitly retired; newly verified claims require
a result even if retired in that batch. Results are compared by the SDK, not
computed here. Snapshot history and caller attribution are retained unchanged.

## Success and failure

Only after every append succeeds, stdout receives a version-1 report with:

- `cash_out_basis: "caller_recorded_not_sensor_verification"`;
- `successor_snapshot`: canonical snapshot bytes encoded as a JSON string;
- `resolutions`: each original query paired with a tagged `belief` (full live
  observations sorted by ID, including provenance) or `abstain` result;
- abstention reasons tagged `identity_required`, `no_evidence`, or `conflict`
  with sorted `observation_ids`;
- `density`: `at`, integer `conflicting` and integer `active`. These exact counts
  avoid floating-point formatting; empty density is 0/0, interpreted as zero.

Canonical means the SDK's deterministic serialization for the same ordered
history, not sorting or rewriting caller transactions. Reloading the successor
and snapshotting again yields identical bytes. Report field order, query order,
and trailing newline are deterministic. No intermediate reports are streamed.

Any invalid input, invalid snapshot, missing/failed cash-out, graph refusal or
limit error exits nonzero, emits no stdout and writes a typed JSON failure to
stderr. It has `stage`, nullable zero-based `batch_index`, and tagged `error`.
For example a second-batch cash-out mismatch returns stage `append`, index 1,
and `{"kind":"cash_out_failed","claim":"..."}`. Earlier successful appends
remain private and are discarded. A malformed later query likewise emits no
success report. Ordinary output transport errors can truncate bytes and exit
nonzero; callers must check exit status and parse the entire JSON document.

## Finite bounds

The reader consumes at most 2 MiB + 1 byte and rejects input above 2 MiB before
JSON decoding, even for a growing file or pipe. At most 64 new batches and 64
queries are permitted. The SDK enforces its existing 1 MiB snapshot, 256 total
observations, 512 total edges, 4096 retained results, 128-byte identifiers,
4096-byte values and 1024-byte result strings. JSON nesting is bounded by
serde_json's default recursion limit. Report growth is finite: one snapshot plus
at most 64 sets of the bounded ledger's observations. No partial-success report
is produced for malformed/oversized input.
