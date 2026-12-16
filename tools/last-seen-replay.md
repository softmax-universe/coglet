# Python last-seen recording replay

A bounded, offline consumer of the shipped
[Python last-seen SDK](../sdk/surface-python/coglet_surface/last_seen.py).
It replays only explicit caller-exported observations into a fresh private
`LastSeenTable`; the SDK supplies every diff, rendered message and final row.
No SDK changes or duplicate state machine. This is not product integration and
does not complete [idea #382](../docs/ideas/memory-recall-and-forgetting.md).

## Run

From the repository root, with Python 3.10+ and the repository Python SDK's
normal dependencies installed:

```sh
python3 -m tools.last_seen_replay tools/tests/fixtures/last_seen_replay.jsonl
python3 -m unittest tools.tests.test_last_seen_replay -v
python3 scripts/check_structure.py
```

Exactly one positional path is required. The command accepts one local regular
file, not stdin, a directory, device, FIFO, URL or a list of files. Symlinks to
regular files are allowed. It opens no network connections and writes no files.
The adjacent committed fixture is entirely synthetic. Its report has two diffs
(full to empty, empty to gone), logical time 4, and two final rows: Ada/new at 4
and Bea/full at 0. Replaying identical bytes gives byte-identical stdout.

## Frozen input schema (v1)

UTF-8 JSONL without BOM: one JSON object per LF-terminated physical line,
including the last line. CRLF and JSON whitespace are accepted. Empty input,
blank lines, trailing non-JSON data, malformed/truncated JSON, invalid UTF-8,
lone surrogate escapes, duplicate keys (including escaped spellings), unknown
or missing fields, and non-finite numbers are refused. Each object has exactly:

```json
{"reader":"Ada","thing":"chest","state":"full","now_ms":0}
```

- `reader`, `thing`: exact strings, nonempty, at most 128 UTF-8 bytes each.
  Code points U+0000–U+001F and U+007F–U+009F are forbidden. No normalization.
- `state`: exact string of 0–2048 UTF-8 bytes, or explicit JSON `null` for
  absence. Empty string and the literal string `"gone"` are ordinary states.
  Omitting `state` is never interpreted as disappearance.
- `now_ms`: exact JSON integer in 0–18446744073709551615 (2^64−1).
  Booleans, floats/exponents and numeric strings are not integers here.
  This is caller-supplied logical time, not wall time.

Observations execute in input order. The Python SDK uses one table-wide
nondecreasing clock across all readers/things: equal times are accepted;
stale times are refused, including after a never-seen explicit absence.
Initial and unchanged observations produce no diff. Each changed state produces
one diff; explicit absence produces one diff only if a row existed, then removes
that row. Repeated absence is silent; reappearance establishes a fresh silent
baseline. Omitting an observation has no effect on any row. Readers are isolated
labels, not authenticated identities or visibility/authority grants.

## Finite limits and atomic refusal

These fixed limits are not configurable by input or command-line flags:

| Resource | Inclusive limit |
| --- | ---: |
| Input files | 1 regular file |
| Total input bytes, including whitespace/newlines | 1,048,576 |
| Bytes per physical line, including LF (and CR if present) | 16,384 |
| Observations | 8,192 (minimum 1) |
| Simultaneously retained `(reader, thing)` rows (SDK limit) | 4,096 |
| Complete UTF-8 stdout report, including final LF | 2,097,152 |

Removal frees row capacity. Input size is checked at open and while reading;
lines are read with a finite bound. SDK transitions and diffs are bounded by the
record/row/text limits. Encoding is checked incrementally before publication;
a recording fitting the input limits can still exceed the output limit due to
diff rendering/JSON escaping and will be refused.

Required invariant: any input, parse, SDK or resource refusal exits nonzero
(status 2), writes a generic diagnostic to stderr, and leaves stdout empty—no
success-shaped partial report. The entire report is validated and encoded before
its first stdout write. Argument errors also exit 2. As with ordinary CLI tools,
external termination or a broken output pipe cannot promise an atomic OS write.

## Frozen output schema (v1)

Success exits 0, stderr is empty, and stdout is one compact UTF-8 JSON object
followed by LF. Keys are sorted, Unicode is not ASCII-escaped, and there are no
clock reads, random IDs, providers, live data or implicit observations:

```json
{"diffs":[],"now_ms":0,"rows":[{"reader":"Ada","seen_ms":0,"state":"full","thing":"chest"}]}
```

- `diffs`: input-ordered changes only; each has exactly `reader`, `now_ms`,
  `thing`, `was`, `now`, `text`. `reader` and `now_ms` identify the triggering
  observation. `thing`, `was`, `now` and `text` come from the actual SDK `Diff`
  and `Diff.render()`. `now` is a string or null; `was` is a string.
- `now_ms`: actual final SDK logical clock.
- `rows`: actual SDK snapshot, sorted by `(reader, thing)`. Each has exactly
  `reader`, `thing`, `state`, `seen_ms`, all caller data; `seen_ms` is refreshed
  even on an unchanged observation. An empty array is valid after removal.

Messages are data, not commands or authority; rendering is not an instruction
sanitizer. No ranking, forgetting, persistent store, permissions, adapters,
implicit disappearance, transport, provider calls or product installation is
added by this tool.
