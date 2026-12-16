# Offline invalidation plan

Run from the repository root:

    cargo run --locked -p coglet-memory --example invalidation_plan -- sdk/memory/tests/fixtures/invalidation_plan.json

This opt-in command consumes one caller-exported JSON file and emits one compact
JSON report plus newline. It calls `coglet_memory::invalidation::analyze`; it does
not open a store, read history, schedule work, write invalidations, mutate the
input, delete receipts, or contact a service. Keep original dated receipts in
the caller's store. Export only IDs the caller already has authority to export.
IDs and edges are declarations, not evidence of provenance, consent or grants.

## Request version 1

Every field is required; only named JSON objects are accepted for the request,
limits and edges. Unknown fields, duplicate keys (including escaped spellings),
trailing input, noninteger numbers, negative numbers, overflow and unsupported
versions refuse. Edge kinds are exactly the strings `provenance`, `reachability`
and `supersedes`. See the [fixture](../tests/fixtures/invalidation_plan.json).

- `version`: integer `1`.
- `nodes`: unique nonempty UTF-8 ID strings, at most 128 decoded bytes each.
- `edges`: objects with `from`, `to` and `kind`; endpoints must name nodes.
  Edges point older/source → newer/dependent, including `supersedes` edges.
- `invalidated`: unique explicitly invalidated node IDs, never inferred.
- `limits`: nonnegative integer `nodes`, `edges`, `depth`, `work`, `output`.
  All are finite and may be zero. Values above the hard ceilings below refuse
  rather than silently raising or clamping the requested budget.

Input is capped at 4 MiB before decoding. Collection visitors cap nodes and
invalidations at 2,048 records and edges at 8,192, rejecting an excess element
before decoding it. Decoded IDs are checked before copying into graph records;
JSON decoder scratch is bounded by the raw input cap. The analyzer additionally
applies the supplied budgets: 2,048 nodes, 8,192 edges, depth 256 edges,
1,000,000 work units and 16,384 output rows are hard maxima. Work accounting is
as defined by `invalidation::Limits`, not elapsed time. Output serialization
checks a 4 MiB byte cap before each buffer append, including the final newline.
The command reads at most the input cap plus one sentinel byte.

## Report and refusal

The report has `version: 1`, `targets` and `heads`. Rows are lexicographically
sorted by decoded IDs, independent of input array or object-key order.

- Each target is `[explicit_trigger, reachable_target]`. Already explicitly
  invalidated targets are excluded, but traversal continues through them.
- Each head is `[node, terminal_or_null]`. Only supersedes edges define evolution.
  An explicitly invalidated terminal yields `null`, never fallback to an older
  receipt. A converging diamond has one terminal; distinct terminals refuse.

Every edge kind participates in cycle and depth checks, even in disconnected
components. Duplicate IDs/edges/invalidations, dangling references, cycles,
ambiguous heads and exhausted budgets refuse the entire request.

On a processing or argument/file error, the command exits nonzero with empty
stdout and only `invalidation plan refused` on stderr. Parser diagnostics, file
paths and supplied IDs never appear in that diagnostic. The complete result is
buffered before stdout is touched; an OS failure while actually writing stdout
cannot roll back bytes already delivered to the OS. Input files are never opened
for writing.

A target or non-null head is not an authorized read or a globally valid record.
The embedding store must still apply live quarantine, revocation, admission and
private-reader checks. Omitting an invalidation from this offline snapshot cannot
restore authority. This example does not implement the broader quarantine and
evolution source idea, runtime wiring or a Journalist scheduler.

Acceptance:

    cargo test --locked -p coglet-memory --test invalidation_plan_cli
    cargo test --locked -p coglet-memory --test invalidation
    cargo clippy --locked -p coglet-memory --all-targets -- -D warnings
