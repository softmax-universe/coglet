# Offline narrator diary inspection

Run from `sdk/surface-go` with Go 1.23 or newer. Input must be an explicitly
caller-exported canonical JSONL diary produced by `NarratorDiary.Encode` (or a
compatible exporter). This tool calls the existing SDK's `ParseNarratorDiary`,
`Recent`, `InjectRecent` and `Replay`; it does not implement another diary format.

Working example (entirely synthetic; no PR or execution claim is verified):

```sh
printf '%s\n' '{"index":0,"run_id":"r1","coglet":"builder","at_ms":0,"text":"I finished run r1 in builder: opened PR 12; waited on CI.","digest":"e1c64a7c0bab7980"}' |
  go run ./cmd/narrator-replay -input - -recent 1
```

The result is one JSON document with `entries: 1`, `head_digest:
"e1c64a7c0bab7980"`, the recent entry, and `replay_boundary`/`replay_text` from
the SDK. Output has a final LF and is byte-identical on repeated invocations
with identical input/options. Strings are JSON-quoted, not terminal-rendered.

For an already exported file:

```sh
go run ./cmd/narrator-replay -input /path/to/caller-export.jsonl -recent 10 -max-bytes 1048576
```

Options:

- `-input FILE`: read only that file. `-` (the default) reads stdin; there are
  no positional arguments or automatic searches for diary/transcript files.
- `-recent N`: select 0 through 50 newest entries, oldest first (default 50).
  The report always counts the entire validated diary. `head_digest` is the
  entire diary's head, even if the recent selection is empty.
- `-max-bytes N`: cap input UTF-8 bytes, including JSON framing and final LFs.
  Default/maximum is the SDK bound, 57,675,776 bytes
  (`NarratorDiaryMaxEntries * (NarratorDiaryMaxLineBytes + 1)`). It must be
  positive and cannot exceed that bound. The reader consumes at most N+1 bytes;
  exact-size input is accepted, while oversize input is rejected, not truncated.

The SDK also enforces its entry count, text, ID and per-line limits. Empty input
is a valid empty diary. Invalid UTF-8, malformed/noncanonical JSONL (including
missing final LF, duplicate keys, unknown fields and alternate whitespace),
duplicate runs, and chain/index drift exit nonzero with a diagnostic on stderr
and no report on stdout. File/open/read/argument/output errors also exit nonzero.
The command never repairs or rewrites input. A broken output pipe can leave a
partial JSON document and a failing exit status; consumers must check status.

`replay_boundary.text_digest` is the SDK's deterministic replay digest for the
selected range; `head_digest` binds its chain head. These FNV-1a drift checks are
not authentication, proof of truth, grants, or execution authority. This is a
local inspection report, not a prompt or a trace integration. The tool does not
write files, acquire transcripts, call models, make network requests, execute
entry content, or inject context anywhere.

Tests build and invoke the actual binary over argv/stdin/files/stdout/exit codes:

```sh
go test ./cmd/narrator-replay
go test ./...
```
