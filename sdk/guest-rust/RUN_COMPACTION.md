# Caller-owned run-boundary planning

`coglet_guest_rust::run_compaction::plan` is an opt-in value API. It does not
read, summarize, rewrite or delete transcripts. No host calls, providers, clocks,
new dependencies, runtime hooks or grants are involved. This is a bounded SDK
phase of [the diary/compaction idea](../../docs/ideas/narrator-diary-and-run-aligned-compaction.md),
not completion of that broader idea.

Run the public example from the repository root:

```sh
cargo run --locked -p coglet-guest-rust --example run_compaction
cargo test --locked -p coglet-guest-rust --test run_compaction
```

The caller supplies a history identity and revision, full half-open covered
extent, ordered complete runs, one explicit active/incomplete suffix and cost
accounting in a single chosen unit. Positions are opaque caller-owned record
boundaries, not inferred timestamps or UTF-8 byte offsets. All runs and the tail
must exactly cover the extent without gaps/overlaps. Complete runs are nonempty;
an empty active tail must have zero cost. IDs are unique (including the active
tail), nonempty, at most 128 UTF-8 bytes and free of Unicode controls. There are
at most 8192 complete runs. Empty history is valid with an explicit empty tail.

The expected history ID/revision must match exactly. The returned `Plan` owns a
copy of this binding, the half-open frozen prefix, complete-run count and exact
frozen/retained costs. “Frozen” describes a proposal for an immutable input
range, not a lock or authentication. The caller must verify the binding and its
accounting against its actual storage before using the proposal. Any revision
change requires replanning. Caller-provided metadata is not proof that a run is
complete; the caller is responsible for that assertion and its record mapping.

Selection follows the existing surface selector's position-based newest-first
whole-run policy, never sorting by ID or skipping an intervening run. Retain the
newest complete run and the entire active tail; greedily retain adjacent older
runs until the complete-run count or retained-cost limit is reached. This yields
the smallest frozen prefix among legal boundaries. Zero-cost ties prefer more
retained runs, up to the count limit. An empty frozen prefix is a successful
no-op, not a refusal.

The guest API is deliberately not a parity alias for surface `select_cut`:
that older utility accepts batches with opaque sequence metadata and always
retains the newest run even over budget. This API adds an explicit active tail,
revision/range validation and strict inclusive finite `retained_cost` and
`frozen_cost` limits. It returns typed `CannotFit` if the newest complete run plus
active tail cannot fit, or the smallest eligible prefix exceeds the frozen-input
budget. It never drops the newest run to manufacture a fit. `frozen_cost` bounds
input to any later caller-owned process; it does not estimate summary size or
promise a post-summary transcript budget.

Every input is validated, including discarded history. Checked u64 accounting
rejects overflow even when both proposed sides might individually fit. On any
`Refusal`, the whole operation fails without a partial plan or mutation.
Validation/error precedence is documented in the public implementation. The API
returns no replacement text and cannot apply a plan; any later summary or
mutation is independently the caller's responsibility.

Named integration tests cover `never_split_run`, `active_tail_retained`,
`no_legal_range_refuses`, `gaps_refused`, `exact_bound`, `replay_identical`, plus
identity, malformed-input, overflow and exhaustive small-cut oracle checks.
