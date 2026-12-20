# Offline reader-perspective replay

Run from a source checkout with Python 3.11+ (stdlib only):

```sh
python3 tools/reader_perspective_replay.py recording.json
python3 -m unittest tools.tests.test_reader_perspective_replay -v
```

The caller must supply only records it is authorized to render, already filtered
for the intended reader. This command does not authorize, select, rank, recall,
check membership or inspect `known_by`. It reads one explicit local file, calls
[the shipped pure renderer](../sdk/surface-python/coglet_surface/reader_perspective.py)
and writes one report to stdout. No network, provider, clock, persistent state,
installed SDK or third-party dependency is used. The source file is not modified.
This is separate from witnessed-memory views and attention replay.

## Recording format

Exactly these fields are required; unknown fields are refused at every level:

```json
{"version":1,"records":[
  {"text":"{alice} met {bob}. {alice} waved.","reader":"alice",
   "bindings":[["bob","Bob"]]},
  {"text":"{alice} met {bob}.","reader":"bob",
   "bindings":[["alice","Alice"]]}
]}
```

Output (UTF-8, compact JSON, one trailing newline):

```json
{"rendered":["You met Bob. You waved.","Alice met you."]}
```

`records` and `bindings` are arrays, including empty arrays. Each binding is an
explicit two-string array `[id, display_name]`, never an object. `text` and
`reader` must be strings. `version` must be the integer 1 (not a boolean or
float). Bindings need not include the reader. Duplicate byte-identical IDs are
refused; canonically equivalent but UTF-8-byte-distinct IDs remain distinct.
No normalization, trimming, case folding or name interpretation occurs.

All rendering semantics belong to the SDK, not this loader: unquoted `{id}`
references use the reader's own `You`/`you`, supplied opaque names, or the unknown
ID itself. Double-quoted text is protected, including an unterminated quotation.
An odd preceding backslash run escapes a quote. Malformed references remain
literal but scanning resumes, so an inner valid opener can render. Names are
inserted once, never reparsed. `You` occurs only at output start or immediately
after `. `, `! ` or `? `; otherwise `you` is used.

## Limits and refusal contract

Inclusive limits:

- File: 1,048,576 raw bytes, read with a limit plus one-byte overrun probe.
- JSON: eight container levels and 256 items in every array. A lexical scan
  applies these limits before the stdlib decoder constructs containers; quoted
  delimiters do not count. Object/key allocations are bounded by the file cap.
- Records: 256. Bindings per record: 256.
- SDK bounds: 128 UTF-8 bytes per nonempty ID/reader, 256 bytes per name (empty
  permitted), 16,384 input bytes and 65,536 rendered bytes per record.
- Complete stdout report: 1,048,576 bytes including JSON escapes and newline.
  Each rendered record is bounded by the SDK before JSON encoding; each encoded
  chunk is checked before appending to the bounded report. Nothing is printed
  until every record succeeds.

Exit 0 means a complete report. Exit 2 means no stdout and one compact JSON line
on stderr, e.g. `{"error":"duplicate_id"}`. CLI argument errors use argparse's
usual usage message and exit 2. Filesystem error details and source text are not
included in refusals. Output-device failures are ordinary OS errors, not a
claim that a report was delivered atomically to a failing pipe.

Loader reason codes are `input_io`, `file_too_large`, `invalid_unicode`,
`too_deep`, `too_many_items`, `invalid_json`, `duplicate_key`, `invalid_fields`,
`invalid_version`, `invalid_records`, `invalid_record`, `invalid_binding` and
`report_too_large`. Renderer refusals retain the SDK's reason codes:
`invalid_reader`, `invalid_text`, `invalid_binding`, `invalid_id`,
`name_too_large`, `too_many_bindings`, `duplicate_id`, `input_too_large` and
`output_too_large`. The loader's earlier array cap means an excessive binding
array reports `too_many_items` before reaching the SDK.

Refusal precedence is deterministic: I/O and raw-byte cap, UTF-8 decoding,
lexical depth/item scan, JSON decoding (including duplicate keys and trailing
data), lone-surrogate validation, exact schema/type validation, then SDK renders
and report budgets in record order. Syntax errors can be preempted by resource
limits. All floats/nonfinite numbers are refused as `invalid_json`; integer
tokens longer than ten characters are also refused before conversion. Duplicate
JSON keys are detected after decoding escapes, not silently overwritten.

## Named acceptance

`tools.tests.test_reader_perspective_replay.ReplayTests` exercises the actual
isolated subprocess from an unrelated working directory: ordinary references,
explicit readers, quote/escape and malformed-reference semantics, sentence
casing, opaque names, exact Unicode identities, repeat determinism, unchanged
recording/SDK bytes, strict schema and Unicode refusals, no partial success,
and inclusive/over-limit file, depth, record, binding, SDK and report bounds.
Run the Python SDK suite separately with `uv run --locked pytest` in
`sdk/surface-python`.
