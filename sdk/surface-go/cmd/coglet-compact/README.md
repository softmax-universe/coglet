# coglet-compact

An opt-in, caller-operated offline driver for the shipped Go `CompactingPrompt`
and `PrefixCompaction` APIs. It assembles the existing gateway `{system, user}`
string input shape; it does not submit it. No provider, network, credentials,
ambient clock, automatic integration, or summarizer is used. All text, logical
milliseconds, occupancy units, external summary prose and trusted local restart
state come from the caller. This is not authenticated provenance or authority,
and makes no cache-hit, token-saving, token-count or cost claim. It is not
completion of the broader context-compaction/tool-deferral ideas.

## Run

From `sdk/surface-go`:

    go build -o /caller/selected/new/coglet-compact ./cmd/coglet-compact
    /caller/selected/new/coglet-compact < /caller/request.json
    go test ./cmd/coglet-compact
    go test ./...

The executable accepts no arguments and reads one JSON object from stdin. It
writes one JSON object plus newline to stdout only after the entire batch has
succeeded. It opens no files, creates no storage and mutates nothing outside its
process. The caller selects any new output destination and owns safe publication
and retention; shell redirection can truncate an existing file, so do not redirect
to an existing snapshot. A stdout I/O failure can leave transport bytes written;
the all-or-nothing guarantee is for request/operation refusal, not broken pipes.

Every refused request exits 1, writes exactly `coglet-compact: refused request`
plus newline to stderr, and writes zero stdout bytes. Diagnostics never quote
payloads. An output I/O failure exits 1 with `coglet-compact: output failed`.
Success exits 0 with empty stderr.

## Input

Field names are exact and case-sensitive. All fields in each object below are
required unless explicitly described as optional. Duplicate decoded keys (even
escaped aliases), unknown fields, explicit nulls, wrong JSON types, missing
fields, malformed JSON, numeric overflow/fraction/exponent notation, invalid
UTF-8, unpaired UTF-16 surrogate escapes and trailing non-whitespace data are
refused. Paired surrogate escapes decode normally. Strings remain opaque prose;
no nested planning or tool schema is interpreted.

The root contains exactly one of `initial` or `snapshot`, and `operations` (an
array with 0..64 entries). Neither selector accepts null. Use an empty batch to
obtain the current binding and a validated snapshot without observation.

Fresh configuration example:

```json
{
  "initial": {
    "prefix": "history\nKEEP\n",
    "cut_bytes": 8,
    "now_ms": 10,
    "expires_ms": 100,
    "hard_ceiling_bps": 9000,
    "stable_system": "RULES\n",
    "input_byte_limit": 1024
  },
  "operations": [
    {"type": "assemble", "now_ms": 11,
     "occupancy": {"Used": 1, "Capacity": 10}, "user_tail": "first"},
    {"type": "stage", "now_ms": 12,
     "summary": {"Binding": {"Generation": 0, "Prefix": "history\nKEEP\n", "CutBytes": 8},
                 "Text": "short\n"}},
    {"type": "assemble", "now_ms": 100,
     "occupancy": {"Used": 1, "Capacity": 10}, "user_tail": "next"}
  ]
}
```

`prefix` is caller-selected compactable prose plus its retained suffix.
`cut_bytes` selects a nonempty UTF-8 byte boundary in that prefix. Keep identity,
kit, schema, grants and other structured constraints outside compactable prose.
`stable_system` can be the system string from `PlanningPrompt.Build()`; each
`user_tail` can be its user string. All text/separators remain caller-owned:
assembly concatenates the current prefix and stable system with no delimiter.
The user string is exactly `user_tail`.

`now_ms` and `expires_ms` are uint64 logical milliseconds; equal clocks are
allowed, regression is refused. `hard_ceiling_bps` is an integer in 1..10000.
`input_byte_limit` is an integer in 1..262144, inclusive, bounding combined
system/user UTF-8 bytes (not JSON framing or tokens). The standing prefix may
exceed that budget until compaction, but every actual assembly must fit it,
including an observation that would otherwise need a summary.

Operation variants, in execution order:

- `{"type":"stage","now_ms":12,"summary":{"Binding":{"Generation":0,"Prefix":"history\nKEEP\n","CutBytes":8},"Text":"short\n"}}`
  retains exactly one externally produced summary against the current exact
  binding. It never activates, even when already expired. A second staged job,
  stale/mismatching binding, empty/whitespace-only summary or invalid cut is
  refused. Binding is descriptive local data, not authorization.
- `{"type":"set_expiry","now_ms":12,"expires_ms":200}` records explicit
  trusted expiry without activation, dropping work, or inferred keepalive.
- `{"type":"assemble","now_ms":13,"occupancy":{"Used":1,"Capacity":10},"user_tail":"next"}`
  observes caller-supplied consistent occupancy units. Capacity must be positive
  and Used must not exceed Capacity (both uint64). Activation is inclusive:
  `now_ms >= expires_ms` OR occupancy reaches the basis-point ceiling. The SDK
  uses overflow-safe integer products. Activation consumes staged work once and
  advances generation. Without staged work it returns `needs_summary`, commits
  its logical clock, and provides no fallback gateway input.

Only the fields listed for that operation variant are accepted. The nested
occupancy, summary, binding and snapshot keys use the SDK's existing exported
Go field spelling, unlike the command's snake_case envelope.

Restore input is `{"snapshot": <previous output snapshot>, "operations": [...]}`.
The snapshot is the SDK `CompactingPromptSnapshot` with every field present:

```json
{
  "Version": 1,
  "Controller": {
    "Version": 1,
    "SourcePrefix": "history\nKEEP\n",
    "SourceCutBytes": 8,
    "Prefix": "history\nKEEP\n",
    "CutBytes": 8,
    "Generation": 0,
    "LastMS": 10,
    "ExpiresMS": 100,
    "HardCeilingBPS": 9000,
    "Staged": null
  },
  "StableSystem": "RULES\n",
  "InputByteLimit": 1024
}
```

`Staged` is the sole nullable field; when non-null it has the same complete
`Binding`/`Text` shape as a stage operation. Restore delegates validation to
`RestoreCompactingPrompt`; it does not infer or verify historical clocks,
generations, provider cache state, grants or authenticity. Only restore from
trusted caller storage. No live state is read implicitly.

## Output and atomic refusal

Output fields are `results` (one ordered result per operation), `snapshot`
(the final complete SDK snapshot), and `binding` (the final SDK binding).
Result `status` is exactly `staged`, `expiry_set`, `preserved`, `activated` or
`needs_summary`. Only `preserved` and `activated` include `gateway_input`, a
map with exactly `system` and `user` string keys. Other statuses omit the field
entirely. A zero-operation batch emits `results: []`.

For the fresh example, statuses are `preserved`, `staged`, `activated`. The
first system is `history\nKEEP\nRULES\n`, the last is `short\nKEEP\nRULES\n`,
and generation becomes 1. Changing a warm tail cannot change prefix bytes.
Another expired observation without new staged work yields `needs_summary`,
not another activation or a fallback request. Explicitly stage further work or
update expiry; nothing does that automatically.

Any invalid operation refuses the entire batch, even after earlier successful
assemblies: no per-operation output, snapshot, or partial gateway request is
published. Operations run against process-local candidate state. In particular,
clock regression, invalid text, binding mismatch and combined-byte overflow
cannot publish mutated state or consume staged work in caller storage. The SDK
owns candidate-state refusal semantics; this command does not reimplement its
compaction, binding, activation, occupancy or restore algorithms.

## Bounds and limitations

- Reads at most 1,048,577 bytes to reject input above 1,048,576 bytes before JSON
  decoding; all whitespace and JSON escape overhead count.
- Before typed decoding, a strict token walk bounds nesting at 16 and visited
  values at 4096, rejects duplicate/unknown keys and enforces at most 64 operation
  records. Individual SDK text limits still apply: prefix 196608 bytes, summary
  16384 bytes and 6000 runes. These are local allocation limits, not protocol or
  token limits.
- Final JSON plus newline is limited to 8,388,608 bytes. Accumulated results are
  checked after each operation; JSON escaping and repeated gateway inputs count.
  Overflow refuses the entire batch, without truncation or partial stdout.
- Identical valid input yields byte-identical output. There are no random IDs,
  timestamps, external state reads or provider-dependent estimates.
- Output intentionally contains caller text. The fixed diagnostic policy does
  not make stdout safe to share. No user data or credentials are discovered;
  callers are responsible for the text they supply and where they send it.
- This is a bounded local assembly utility, not an automatic production
  compaction scheduler, summary generator, gateway client, cache measurement,
  authorization mechanism, authenticated checkpoint format or tool deferral
  implementation.
