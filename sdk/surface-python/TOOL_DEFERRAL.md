# Recorded catalog tool deferral report

This opt-in offline command reports what the existing pure
`coglet_surface.tool_deferral.project` would keep in full versus defer to a
names-only stub for one caller-exported recording. It implements only the
recorded byte-accounting slice of [idea #659](../../docs/ideas/context-guru-cache-aware-compaction-and-tool-deferral.md);
the idea stays open. It never infers grants or private-reader authority, calls a
provider or tokenizer, changes a prompt, or estimates tokens, cache hits, cost or
savings. Counts are encoded UTF-8 JSON bytes only.

From this directory:

```sh
uv run --locked python -m coglet_surface.tool_deferral_cli examples/tool_deferral.json
uv run --locked pytest tests/test_tool_deferral_cli.py tests/test_tool_deferral.py
```

## Input contract

Exactly one existing regular UTF-8 file path (no stdin, FIFO or device). One JSON
object with exactly these keys:

- `catalog`: `{identity, tools}`; `tools` is an ordered list (at most 256) of
  `{tool_id, schema, eligible}` plus optional `schema_sha256`. `schema` is opaque
  text; its SHA-256 is computed from its UTF-8 bytes and a supplied
  `schema_sha256` must equal it. `identity` is `{catalog_id, revision, sha256}`;
  its `sha256` must equal the catalog digest recomputed by `GrantedCatalog`.
- `history`: `{identity, start, through, complete, invocations}`, where each
  invocation is `{tool_id, logical_time}`. `through` must equal `logical_time`.
- `request`: `{identity, tool_ids}` (explicit expansion requests).
- `logical_time`, `previous_logical_time` (integer or `null` for the first call).

`identity` in `history` and `request` must equal the catalog's (stale revision or
digest is refused). Unknown or duplicate IDs, time regression, unknown fields,
duplicate keys, non-integer numbers (floats, booleans, `NaN`), non-string
schemas, lone surrogates and trailing input are refused by strict parsing plus
`project`'s own validation.

## Output

One deterministic JSON line: `full_tools`, `deferred_tools`, exact
`full_encoded_bytes`, `projected_encoded_bytes`, `omitted_encoded_bytes`, and per
tool `full_entry_bytes`, `projected_entry_bytes` and `reason` (`used`,
`requested`, `ineligible`, `unused_complete_history`, `history_incomplete`).
Per-tool bytes plus `framing_bytes` (`[`, `]`, commas) are reconciled against
`project`'s totals; a mismatch is a refusal. An incomplete history keeps every
tool full (omitted is 0); used and requested tools always stay full.

Caps: 8,388,608 input bytes (read with a nonblocking regular-file read bounded
by cap plus one sentinel byte), `tool_deferral.Limits` defaults for tools,
invocations, request IDs and encoded sizes, and 524,288 output bytes. Any failure
exits 2 with empty stdout and a fixed payload-free stderr message; the input file
is opened read-only. `--help` prints usage.
