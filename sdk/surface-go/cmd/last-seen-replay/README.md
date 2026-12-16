# Offline Go last-seen replay

From `sdk/surface-go`:

```sh
go test ./cmd/last-seen-replay
go run ./cmd/last-seen-replay cmd/last-seen-replay/example.jsonl
```

This command consumes an explicit caller-exported recording through the shipped
`surface.LastSeenTable.Look` API. It has no network, provider, live-data source,
wall clock, persistence integration or authority effect. It exercises only the
once-only last-seen portion of the memory idea, not product integration or the
rest of issue #382. The SDK is unchanged.

## Frozen input contract (version 1)

Supported platforms: Unix (including Linux and macOS). Nonblocking open followed
by descriptor validation refuses named pipes without waiting for a writer.

Exactly one positional path to a regular local file is required (no stdin,
directory, device or multiple-file mode). Input is nonempty UTF-8 JSONL: one
object per line, including a mandatory final LF. Blank lines, BOMs, malformed or
truncated JSON, trailing JSON values, duplicate/unknown fields, missing fields,
invalid UTF-8 and unpaired UTF-16 surrogate escapes are errors. JSON whitespace
and CRLF are accepted; CR counts toward the line byte bound. Key ordering is
irrelevant; JSON escapes in keys are accepted with decoded-name duplicate checks.

Every object has exactly these four case-sensitive fields:

| Field | Type and range |
| --- | --- |
| `reader` | Nonempty UTF-8 string, at most 128 decoded bytes, no Unicode control characters |
| `thing` | Same constraints as `reader` |
| `state` | UTF-8 string of 0–2048 decoded bytes, or explicit JSON `null` meaning absent |
| `logical` | JSON integer spelled with digits only, 0–18446744073709551615 (uint64) |

IDs, states, row capacity and clock are validated by the actual SDK. Empty string
is present, not absence. Missing `state` is invalid; no omitted object or end of
file implies disappearance. `logical` accepts no sign, fraction, exponent,
boolean, string or null. JSON itself disallows leading zeroes. All readers share
one nondecreasing SDK logical clock: equal times are valid; any regression fails,
even for a different reader. Unknown absence advances the clock too.

Finite hard limits (not configurable):

| Resource | Maximum |
| --- | --- |
| Input file / bytes read | 4,194,304 bytes |
| One line excluding LF, including any CR/whitespace | 16,384 bytes |
| Observation records | 8,192 |
| Retained `(reader, thing)` rows across readers | 4,096 (SDK) |
| Encoded output including final LF | 8,388,608 bytes |

At most one bounded file is buffered, then evaluated in recorded order. All
validation, SDK application and output encoding complete before stdout is
written. Any input/read/SDK/limit error exits 1 with a diagnostic on stderr and
zero stdout, including failures after earlier changes. As with any CLI, an OS
stdout write failure can leave a partial write; no claim of atomic delivery to a
broken pipe is made. No files are written. A caller must not mutate the source
file concurrently; reads are byte-bounded even if it grows.

## Frozen output contract (version 1)

Success exits 0 with one compact UTF-8 JSON object and LF. The object has exactly
`diffs` (array), `rows` (array), and `logical` (uint64 final SDK logical time).
No elapsed time, paths, random values or implicit observations are emitted.

Each `diffs` entry has exactly `record` (1-based input record), `reader`,
`logical` (observation timestamp), `thing`, `was`, `now`, and `report`. Reader,
thing and states are strings; `now` is a string or null. `thing`, `was`, `now`
and the literal `report` are taken from the SDK diff and its `Render()` method,
not inferred by a second diff engine. Entries are in observation order. Initial,
unchanged and unknown-absent observations emit no diff entries. A change updates
the baseline once; absence emits one disappearance and removes the row; repeated
absence is silent; reappearance starts a new silent baseline.

Each `rows` entry has exactly `reader`, `thing`, `state` (all strings), sorted by
reader then thing using Go string byte order. This projection of successfully
applied observations is the final retained state; its count is checked against
SDK `Len()`. Disappearance frees capacity. Reader baselines remain isolated.
Empty arrays serialize as `[]`, not null. JSON escaping is Go `encoding/json`'s
deterministic encoding (including HTML-sensitive characters); decoded report
strings are SDK literals, not terminal/HTML-safe markup. Treat them as data.

The committed synthetic fixture emits two diffs (full to empty, then gone) and
retains alice's returned chest plus bob's untouched locked chest at logical 2.
Repeated runs over identical bytes produce byte-identical output. Tests execute
the built command for success, replay identity, usage and late-error refusal,
and exercise schema, Unicode, SDK semantics and all finite bounds.
