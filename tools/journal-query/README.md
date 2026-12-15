# Offline public journal query

`query.py` is a Python 3.9+ stdlib-only, read-only operator tool. It accepts ONE
explicitly selected complete ABI 1.0 JSON trace export, not a live WAL/database,
CBOR journal stream, directory, visualizer projection, URL or compressed file.
It never discovers journals, opens sidecars, walks directories, repairs input,
contacts a service, dispatches effects or grants cross-coglet access. Run it from
this checkout: its fixed shape contracts are `spec/messages/{abi,common}.schema.json`.
No package installation is required.

Unlike `coglet journal-query` (the Rust metadata/pagination command), this tool
returns exact retained event values, literal substring matches, counts and the
SHA-256 of the original input bytes. It has no pagination or synthetic fallback.

## Commands against real runtime output

The repository already retains a complete WAMR Gridbot export compressed at
`tools/visualizer/native/fixtures/m2-gridbot-trace.json.xz`. Its adjacent
`provenance.json` records the real producer command, source SHA, independent
reexecution, changed-guest/seed refusals and uncompressed byte hash. This is NOT
the incomplete `tools/visualizer/tests/fixtures/*-trace.json` display projection.
Explicitly decompress this one selected fixture outside the CLI:

```sh
python3 -c 'import lzma,pathlib; pathlib.Path("gridbot-export.json").write_bytes(lzma.decompress(pathlib.Path("tools/visualizer/native/fixtures/m2-gridbot-trace.json.xz").read_bytes()))'
python3 tools/journal-query/query.py gridbot-export.json --start-step 1 --end-step 8 --event-kind sim.gridbot_state
python3 tools/journal-query/query.py gridbot-export.json --contains '"done":true' --count
```

The first command returns four observations at steps 1, 3, 5, 7, preserving every
field in their event envelopes/payloads. The second returns `matching_count: 1`.
Both bind `input_sha256` to
`c094176ba7d64fab5c36a968567696e4e665632dc025e37f340a7c239532ecd2`
(the original 49,185,271 uncompressed bytes, unchanged). The fixture was produced
by real WAMR simulator execution; it is not evidence of a deployed user's data.
Do not use private production exports without existing operator authorization.

## Query contract and refusals

- `--start-step` is inclusive; `--end-step` is exclusive, defaulting to archive
  length. Steps are trace-local, contiguous from zero. Empty ranges/archives are
  successful empty results; negative/reversed/out-of-archive ranges are refusals.
- `--event-kind`, `--event-source` and `--correlation-id` match exact envelope
  `kind`, `source` and `correlation_id` values on the SAME event, never payload
  fields or separate events in a batch. `query_file` exposes these as `kind`,
  `event_source` and `correlation_id` keyword arguments (default `None`).
  `--contains` is a literal substring of
  sorted-key compact, unescaped-Unicode JSON for the COMPLETE event envelope.
  JSON string escaping applies (a literal newline is represented as `\n`). No
  regex, normalization, tokenization, summarization or float coercion occurs.
  Filters are ANDed; each is 1..256 UTF-8 bytes when supplied.
- One deterministic JSON object plus LF is emitted, with `input_sha256`,
  `matching_count` and `rows`; `--count` omits `rows`. Each row includes `step`,
  `event_index`, and the exact event JSON value. Object key whitespace/order is
  canonicalized, not the original spelling; integers and strings are lossless.
  Batch order is authoritative, NOT cross-source `seq` ordering. All records are
  validated, including those outside the requested range and in count mode.
- Closed ABI/common shapes, blob pins, Git SHA-256 snapshot hashes, deterministic
  CBOR record hashes, identity/step/time/previous chains, and embedded canonical
  inbox JSONL are checked. This is NOT a runtime reexecution, full temporal-effect
  verifier, signature/authentication check or proof of the producer's cutoff.
  Use the runtime's importer/replay and independently authenticated export receipt
  for those purposes. Input-byte hashes preserve identity, not authority.
- Supported public event kinds are deliberately closed: `sim.gridbot_state`,
  `runtime.manage_step`, `runtime.timer`, `runtime.inbox`, `action.outcome`,
  `runtime.action_rejected`. Unknown/private kinds in direct events or embedded
  inbox lines refuse the entire query, not silently disappear. Runtime-private
  `/data/runtime/*` snapshots refuse. No filesystem snapshots, host calls, blob
  bodies, log entries or inbox message bodies are printed or searched. A
  runtime.inbox event remains its exact `{index,id}` wake, not an invented copy
  of the enclosed observation.
- ABI 1.2 guest-read/private archives, database/other versions, mixed versions,
  extra fields, incomplete projections, malformed/truncated JSON or inbox lines,
  duplicate keys, floats, non-finite values, lone surrogates and bad hashes refuse.
  Existing export privacy is not changed. This tool is not an anonymizer; an
  event kind string cannot authenticate public provenance. Operator authorization
  and custody of the selected export remain prerequisites.
- Finite ceilings (only lowerable): input 64 MiB, physical input line 64 MiB,
  4096 steps, 65536 events, 65536 output rows, 4 MiB output, nesting depth 64,
  2,000,000 work units (profile/schema visits, records, scans). CLI switches are
  `--max-input-bytes`, `--max-line-bytes`, `--max-steps`, `--max-events`,
  `--max-rows`, `--max-output-bytes`, `--max-work`. Byte limits also bound JSON
  parsing, hashing and encoding work; work units are not CPU instructions or a
  wall-clock deadline. Large fixed snapshots can dominate time. The 64 MiB line
  limit admits the runtime's compact one-line Gridbot export.
- All success output is buffered until full validation/filtering/budget checks
  finish. A refusal exits 2 with empty stdout and a fixed stderr message that
  never echoes input fragments. No clipped rows or misleading partial count is
  returned. Symlink final components, FIFOs, devices and directories refuse;
  the selected file is opened read-only/nonblocking and checked for read-time
  changes. Supply immutable offline exports, never live files. No live DB API
  is imported or used; selecting arbitrary bytes does not make them an export.

## Tests and measured limits

```sh
python3 -m unittest discover -s tools/journal-query -p 'test_query*.py' -v
python3 scripts/check_structure.py
# Explicitly GENERATED test data, not a runtime successful execution sample:
python3 tools/journal-query/test_query.py --generate generated-1000.json
python3 tools/journal-query/query.py generated-1000.json --start-step 100 --end-step 900 --contains 雪 --count
```

The generator produces a full schema/integrity-valid archive using existing
normative fixture code/provenance pins, a public subscription manifest and recalculated records. It is
NOT labeled native execution or replay proof. Its 1000 observations include
`café 雪 🦊`. The query returns exactly 800; step 999 compares equal to its
original event, and source bytes/hash remain unchanged. At this implementation
head the generated input is 5,023,924 bytes, SHA-256
`3d079b0a5f4a1c7f437f7c790de0afda83cc16edb41a53d563f4384b1a84727f`.

Measured on the Linux x86_64 worker with Python 3.14: median 1008.847 ms over
three in-process runs for full file read + validation + count. This MISSES the
idea's <50 ms target; host load/version and snapshot size affect results, and CLI
startup adds overhead. The test prints fresh measured timing without claiming a
portable latency guarantee. Exactness/resource/privacy tests are enforced,
not an unreliable shared-host timing threshold.

## Empirical idea closeout (bounded slice only)

This delivers an exercised offline operator query, not the whole
[PRO-LONG idea](../../docs/ideas/prolong-programmatic-journal-and-explicit-state.md).
The idea stays proposed. Its <=4 KiB explicit runtime/owned-DB state, restart
round-trip consistency, capability-checked guest query API, general payload
entity queries, private observations, and <50 ms runtime replay/query
acceptance remain UNIMPLEMENTED or unqualified. Exact envelope identity
filters are only a bounded offline slice, not a general entity resolver.
No ABI, capability, runtime-state, frozen schema, CI, runtime export policy
or production default changes are made here.
