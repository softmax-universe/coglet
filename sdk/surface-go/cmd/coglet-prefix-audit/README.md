# Recorded accepted-request prefix audit (Go)

From `sdk/surface-go`:

```sh
go run ./cmd/coglet-prefix-audit cmd/coglet-prefix-audit/example.jsonl
go test ./cmd/coglet-prefix-audit
go test -run PromptPrefixLint .
go vet ./cmd/coglet-prefix-audit
```

This opt-in offline command follows the existing [Python input/output contract](../../../surface-python/PREFIX_AUDIT.md). Pass exactly one existing regular UTF-8 JSONL file, or `--help`. There is no stdin or output-file option. Files are opened read-only and never replaced. Each nonblank line has exactly `stream_id` (nonempty string, at most 256 UTF-8 bytes), `accepted` (explicit boolean), and optional `system` (string, never null). Unknown/duplicate keys, trailing JSON, invalid UTF-8, lone surrogates, nonfinite values and invalid types are refused even for rejected requests.

Limits are fixed: 1,048,576 total bytes, 65,536 bytes per physical line including newline, 4,096 records, 128 streams and 524,288 report bytes. ASCII-whitespace blank lines count toward byte limits and physical indices. Reads are unbuffered and bounded by the remaining input/line cap plus one sentinel byte; parsing is confined to a bounded line. The full bounded report is validated before writing stdout. Invalid/empty/over-limit recordings exit 2, with empty stdout and only `prefix audit: invalid or over-limit recording` on stderr. Valid unchanged recordings exit 0 with empty stdout. Output I/O failures cannot guarantee atomic delivery to a broken pipe.

The command reuses `ObservePromptPrefix` without changing the library. The first accepted system string seeds its stream, including an empty string. Rejected requests and missing systems preserve the baseline. Each later accepted byte change warns and advances only that stream. Repeated accepted strings silently advance the previous accepted request index. Whitespace and Unicode are not normalized.

Warnings are deterministic JSONL with exactly `previous_request_index`, `previous_sha256`, `request_index`, `stream_index`, and `system_sha256`. Indices are 1-based physical line indices; stream ordinals follow first appearance, even if initially rejected or missing a system. No labels or prompt text are emitted. SHA-256 digests can still disclose guessable text; keep reports caller-owned. The synthetic example is byte-identical to the Python fixture and warns at requests 4, 6 and 7. `TestPythonExampleGolden` executes the existing Python command and compares actual output bytes, rather than embedding an invented golden.

This tool only audits caller-recorded acceptance. It does not submit requests, infer provider acceptance, grants or private-reader authority, measure cache hits, or change scheduling. It implements a narrow diagnostic slice of [the scheduling/prefix-cache idea](../../../../docs/ideas/think-scheduling-and-prefix-cache.md); the broader idea remains open.
