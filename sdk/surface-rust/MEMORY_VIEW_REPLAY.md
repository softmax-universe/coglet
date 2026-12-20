# Recorded memory view replay

Run from the repository root:

```sh
cargo run --locked -p coglet-surface-rust --example memory_view_replay -- sdk/surface-rust/tests/fixtures/memory_view_replay.json
cargo test --locked -p coglet-surface-rust --test memory_view_replay_cli
```

This offline example calls the shipped SDK `memory_view_projection::project`
for each reader in each membership snapshot. It reports visible record IDs and
added/removed IDs relative to that reader's preceding snapshot (initially empty).
The committed fixture is synthetic: Alice leaves a shared group and loses `z`,
but retains her writer/witness records `A` and `é`. Overlapping groups do not
transfer knowledge transitively; PerCharacter never broadens a view. The writer
is implicitly a witness. IDs and deltas sort by raw UTF-8 bytes, without Unicode
normalization or case folding. Reader and snapshot order follow the input.

## Scope and caller provenance

This is ADVISORY presentation metadata, NOT an authorization boundary or evidence
of actual witnessing. The caller must authorize ALL supplied metadata, including
excluded records and unused groups, and supply truthful witness and current
membership snapshots. `provenance` is a required caller-supplied label echoed in
the report, not verified authority. Report IDs are not payload handles or grants.

No payload lookup, network/provider, clock, secrets, discovery, automatic prompt
insertion, renderer changes, authorization changes, transitive sharing or retained
group knowledge are involved. Each snapshot supplies membership afresh; previous
visible IDs are retained only to compute the report delta, never to grant visibility.
This does not integrate a runtime or complete the broader memory recall idea.

## Strict local JSON input

Pass exactly one local file path, not stdin or a URL. The fixture shows the schema:

- Top level: `provenance` (label), `records` (array), `readers` (ID array),
  `snapshots` (ordered array).
- Record: `id`, `writer_id`, `witness_ids` (ID array).
- Snapshot: `id` (unique local label), `groups` (array).
- Group: `id`, `sharing` (exactly `Shared` or `PerCharacter`), `member_ids` (ID array).

All fields are required. Unknown or duplicate keys (including escaped spellings),
wrong types, invalid UTF-8, malformed/truncated JSON and trailing data refuse.
There is no payload field. All labels/IDs are nonempty, control-free and at most
128 UTF-8 bytes. SDK validation rejects duplicate record IDs, group IDs, witnesses
or members, even in unused groups. Reader and snapshot IDs must also be unique
within their collections. Cross-collection ID reuse is allowed.

Inclusive replay caps: 1,048,576 input bytes, 8 container levels, 50,000 lexical
nodes (strings including keys, containers and primitive tokens), 512 records,
16 readers, 16 snapshots, 64 reader/snapshot pairs. Readers and snapshots must
be nonempty; records and groups may be empty. Shipped SDK caps also apply: 64
groups per snapshot, 64 members per group and 64 effective witnesses per record
INCLUDING the implicit writer. These are local resource limits, not wire limits.
The byte cap bounds allocation before typed parsing; the depth/node preflight
runs before deserialization. Output is bounded by the row and ID limits.

The full recording is validated and the entire report serialized before a single
stdout write. Input refusal exits nonzero with an empty stdout and a diagnostic
on stderr. A successful invocation emits one compact JSON report plus newline;
repeating identical input yields byte-identical output. As with any CLI, output
I/O failure can interrupt delivery; it is not an input-validation success claim.
