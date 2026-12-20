# Recorded accepted-request prefix audit

This opt-in offline command diagnoses exact system-prefix changes in caller-owned
JSONL recordings. It reuses `PromptPrefixState` / `observe_prompt_prefix`; it does
not dispatch requests, infer actual acceptance, measure cache hits, or change
transport/guest linting. It implements only the recorded acceptance-aware stream
audit slice of the scheduling/prefix-cache idea, not its scheduling proposals.

From this directory, run the checked-in synthetic recording:

```sh
uv run --locked python -m coglet_surface.prefix_audit_cli examples/prefix_audit.jsonl
uv run --locked pytest tests/test_prefix_audit_cli.py tests/test_prompt_prefix_lint.py
```

## Input contract

Pass exactly one existing regular UTF-8 file path (no stdin, FIFO, device or output
path). Blank lines (ASCII whitespace only) are skipped, but still count toward byte
caps and physical line indices. Each nonblank line must be a JSON object with exactly:

- `stream_id`: nonempty string, at most 256 UTF-8 bytes (caller-selected identity).
- `accepted`: explicit JSON boolean, supplied by the caller.
- `system`: optional exact string. Omit it for a missing system; `null` is refused.

Empty input, unknown fields, duplicate keys, invalid types, nonfinite JSON values,
invalid UTF-8 and lone Unicode surrogates are refused, even on rejected requests.
There is no normalization, trimming or reserialization of system text before the
existing helper observes it. JSON escaping is decoded normally.

The first accepted string in each stream silently seeds a baseline, including
`""`. Rejected requests and missing systems preserve it. A later accepted byte
change emits a warning and advances that stream only; returning to an older
prefix warns again. A repeated accepted string is silent. Each warning identifies
the last accepted request with a system, even if that request repeated the same
prefix; missing/rejected records never become that previous request.

## Output and refusal

Output is deterministic JSONL, in input order, only for changes. All indices are
1-based: `request_index` is the input line, `previous_request_index` locates the
previous accepted request with a system in that stream, and `stream_index` is its
first-seen ordinal (including rejected/missing-system first appearances). The only
other values are `previous_sha256` and `system_sha256`, lowercase SHA-256 hex from
the existing helper. No stream labels or system strings are emitted. Digests can
still disclose guessable text; treat reports as caller-owned diagnostic data.
The fixture emits warnings at requests 4, 6 and 7, for streams 1, 2 and 1.

Fixed caps (no user-controlled expansion): 1,048,576 total input bytes, 65,536
bytes per line including newline, 4,096 records, 128 streams and 524,288 output
bytes. Input reads use unbuffered regular-file reads bounded by the remaining
total/line cap plus one refusal sentinel byte; JSON parsing is limited to that
line. The report is bounded and buffered in memory; any invalid tail or limit
failure exits 2 with empty stdout and a fixed payload-free error on stderr. No
tracebacks, paths, labels or system content appear in refusal messages. An
unchanged valid recording exits 0 with empty stdout. `--help` prints usage.
There is no output-file option and the input is opened read-only, never replaced.
Filesystem/output I/O failure cannot promise atomic delivery to a broken pipe;
all-or-nothing buffering applies to recording validation and report bounds.
