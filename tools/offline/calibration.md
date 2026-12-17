# Offline decision calibration

A stdlib-only Python 3 CLI for the per-question learning loop in
[typed decisions, section 4](../../docs/ideas/typed-decisions-system-one.md#4-learning-loop).
It measures confidence against explicitly labeled correctness, not option order
or worst-pick scoring. It does not import or depend on [decision eval](eval.md).
This is an offline export format, not a change to any frozen wire/journal schema.

## Run

Supply both input paths explicitly (no journal discovery, stdin, provider or
network calls). JSON is the default; text uses the same statistics.

```sh
python3 -B -m tools.offline decision calibration --decisions decisions.jsonl --outcomes outcomes.jsonl
python3 -B -m tools.offline decision calibration --decisions decisions.jsonl --outcomes outcomes.jsonl --format text
python3 -B -m unittest tools.offline.tests.test_calibration -v
```

The CLI writes only the report to stdout, never modifies either input, and emits
no partial report on invalid input (diagnostic on stderr, exit status 2).
Success exits 0. Redirect stdout yourself if you want to retain a report.
Inputs must be regular UTF-8 JSONL files, one object per line; a final newline
is optional. Empty files are valid; blank lines, BOMs and comments are not.

## Export a recorded local mock fixture

The operator-invoked `decision-calibration-export` binary in `coglet-llm` feeds
this existing report directly. It never discovers journals or calls a provider.
Use only explicitly supplied, caller-authorized local mock fixtures, not private
production data. Selecting a path or identity is not new disclosure permission.
The public library composition is `decide::calibration::{ExportRequest,
export_fixture, read_manifest}`; `ExportRequest` contains the original `DecideAsk`
and a map from every original question name to an exact versioned report identity.

Run this complete synthetic example from the repository root (choose a new path):

```sh
cargo run --locked -p coglet-llm --example calibration_fixture -- /path/to/new-fixture
cargo run --locked -p coglet-llm --bin decision-calibration-export -- --mock-journal /path/to/new-fixture/mock.sqlite --requests /path/to/new-fixture/requests.json > /path/to/new-fixture/decisions.jsonl
python3 -B -m tools.offline decision calibration --decisions /path/to/new-fixture/decisions.jsonl --outcomes /path/to/new-fixture/outcomes.jsonl
cargo test --locked -p coglet-llm --test decision_calibration
```

The example creates only synthetic data and an empty outcome file (zero label
coverage, unknown accuracy). Label outcomes externally using the exported
`decision_id` and identical `question`; the exporter never infers correctness.
It preserves Choice/Score confidence and uses existing Noul certainty
`max(P(true), P(false))`, not P(true) alone.

The manifest is a JSON array of objects with exactly `request` and `questions`.
`request` is the original journal request JSON (id, model, state, questions),
not a normalized reconstruction. `questions` maps every original question name
to an explicit versioned identity, e.g. `{"interrupt":"example.interrupt.v1"}`.
Versions/semantics are caller-owned: the exporter isolates exact identities but
cannot detect reuse of an identity after a semantic change. Manifest bytes must
be canonical compact sorted-key JSON, optionally ending in one newline. Python
can write it using `json.dumps(value, sort_keys=True, separators=(",", ":"),
ensure_ascii=False, allow_nan=False)`; the example writes the same form in Rust.
Duplicate keys, extra fields and noncanonical bytes refuse rather than silently
normalizing an ambiguous original request.

Close/checkpoint the fixture journal before exporting. The exporter opens an
existing regular SQLite database in read-only immutable mode, refuses WAL/SHM/
journal sidecars and never creates a database, schema or sidecar. It does not
synchronize concurrent writers: the operator must provide a stable closed
snapshot. It verifies each requested recording using existing exact-request
replay validation; pending, missing, conflicting or corrupt records refuse the
whole export, including when an earlier requested record was valid. Unselected
recordings are neither discovered nor exported. No stdout bytes are written
until the complete export passes. Failure exits 2 with a static diagnostic that
never echoes a path, state, prompt, image, answer, usage or SQLite error.

Output rows have exactly the report's three fields, without payload/usage.
Decision IDs are domain-separated SHA-256 of length-prefixed UTF-8
(request-id, original-question-name) tuples, retaining all 256 bits as lowercase
hex. They are stable across exports and distinct across questions, without raw
request IDs or ambiguous delimiter concatenation. This is identity hashing, not
anonymization or a permission grant. Question identities themselves are explicit
caller-authorized output and must not contain private payloads.

Fixed limits: 16 MiB closed DB; 8 MiB manifest/original request total/output;
256 requests; 32 questions per request (8,192 exported records); existing 1 MiB
per-request/per-result replay limits. Oversized BLOB lengths are refused before
loading them. Repeated request IDs refuse. All limits are implementation bounds,
not new wire/ABI contracts or tuning knobs. The report and frozen journal schema
are unchanged; this does not implement the source idea's broader learning loop.

## Explicit records

Each decision has exactly these three fields:

```json
{"decision_id":"call-1/route","question":"face.route.v1","confidence_millionths":800000}
```

Each outcome has exactly these three fields:

```json
{"decision_id":"call-1/route","question":"face.route.v1","correct":true}
```

`decision_id` uniquely identifies one answered question, not a multi-question
call. Both identities are case-sensitive strings of 1..256 Unicode scalar
characters; they are not normalized. A caller exporting a multi-question call
must assign distinct decision IDs. Use a stable question identity including a
version when semantics change: the tool isolates exact question strings but
cannot detect that an exporter reused a name for a different question.

Confidence is an integer in 0..1,000,000 inclusive, never a float or boolean.
`correct` is exactly `true`, `false`, or `null`; null means unknown. A missing
outcome is also unknown. Correctness must be assigned externally against the
recorded answer; the CLI does not infer a label from a game result or answer.
Outcomes may be in any order, but each must reference an existing decision with
the identical question. Even unknown outcomes must match. Duplicate decision
IDs, duplicate outcome IDs, unknown IDs, mismatched questions, extra/missing
fields, duplicate JSON keys at any depth, nonfinite numbers, floats, and
out-of-range confidence are errors, not skipped records.

Limits are fixed, not tuning knobs: 8 MiB per input (including whitespace),
16 KiB per line (including its newline), and 100,000 records per input. File
size is checked before reading; bounded reads also enforce bytes if a file
grows. Each line and the record count are bounded before JSON decoding and
retention, so a giant JSON array or line cannot be materialized. Deeply nested
or malformed JSON is refused. Inputs should be stable snapshots; concurrent
writers are not synchronized. No unbounded file reads or automatic discovery.

## Report semantics

Output has `report_version: 1`, `scale: 1000000` and a `questions` list sorted
by question identity. Each question always has ten bins in ascending order:
[0,100000), [100000,200000), ..., [900000,1000000]. Only the last upper bound
is inclusive, so confidence 1,000,000 belongs to the last bin.

For each question and bin:

- `sample_count` counts all decisions, including unknown outcomes.
- `labeled_count` counts only boolean outcomes.
- `missing_outcome_count = sample_count - labeled_count` includes null labels
  and absent outcomes.
- `coverage_millionths = labeled_count / sample_count`, scaled by 1,000,000.
- `observed_accuracy_millionths = correct_count / labeled_count`, scaled.

Each bin also reports `mean_confidence_millionths` over labeled decisions only
and `calibration_error_millionths`, the absolute difference between its exact
mean confidence and exact observed accuracy. The question's
`expected_calibration_error_millionths` is the labeled-count-weighted mean of
bin errors, computed from unrounded integer sums. All division rounds to the
nearest integer, ties upward, using integer arithmetic only. JSON uses `null`
for undefined ratios (zero denominator), text uses `unknown`. In particular,
an unlabeled bin never has zero accuracy/error masquerading as a measurement.
An empty bin has null coverage; a populated, entirely unlabeled bin has zero
coverage and null accuracy/confidence/error. An empty dataset has no questions.
There is no global pooled accuracy or calibration error across questions.

Example: decisions at 800,000 and 850,000 confidence, labeled true and false,
share a bin with sample/labeled count 2, coverage 1,000,000, mean confidence
825,000, observed accuracy 500,000, and calibration error 325,000. Adding an
unlabeled 890,000 decision changes sample count to 3 and coverage to 666,667,
not accuracy, mean labeled confidence or calibration error.

Reports contain no timestamps, source paths or provider metadata; input record
order does not affect output. Without threshold arguments, output is unchanged.
The tool performs no threshold
tuning, distillation, automatic labeling, inference, or input mutation. Coverage
and calibration describe only the supplied labeled subset, not a claim that
missing labels are random or that deployment confidence is calibrated.

## Supplied-threshold routing coverage (optional)

Repeat `--threshold-millionths INTEGER` to describe the rule
`confidence >= threshold` for explicitly supplied cutoffs, for example:

```sh
python3 -B -m tools.offline decision calibration --decisions decisions.jsonl --outcomes outcomes.jsonl --threshold-millionths 800000 --threshold-millionths 1000000
```

Each value must be 1..7 ASCII decimal digits representing an integer in
0..1,000,000 inclusive. No signs, whitespace, floats, booleans or exponents.
At most 32 arguments are accepted, counting duplicates before deduplication.
Invalid arguments exit 2 with empty stdout before opening either input.
This bounds work to at most 32 comparisons per decision. These limits are not
CLI tuning knobs. Reordered/duplicate cutoffs produce the same report, sorted
ascending, with one row per distinct cutoff per question.

Only when cutoffs are supplied, each question adds a `thresholds` list (text
adds threshold lines). Every row contains:

- `threshold_millionths`: the supplied cutoff, not a suggested threshold.
- `acted_count`: all decisions at or above the cutoff, including unknown labels.
- `escalated_count`: all decisions below it. The two counts sum to the
  question's `sample_count`; these are hypothetical partitions, not actions.
- `acted_labeled_count`: acted decisions with boolean outcomes.
- `acted_unknown_count`: acted decisions with absent or null outcomes.
- `acted_label_coverage_millionths`: acted labeled / acted count, scaled.
- `acted_observed_accuracy_millionths`: correct acted / acted labeled, scaled.

Rates use the same integer rounding as other statistics. Zero denominators are
JSON `null` / text `unknown`. An all-escalated question has null acted label
coverage and accuracy; an acted-but-unlabeled subset has zero label coverage
and null accuracy, never zero accuracy. Unknown labels do not count as wrong.
Threshold 0 acts on everything; 1,000,000 acts only on confidence exactly
1,000,000. No questions are invented for empty input.

This is descriptive, per-question analysis of supplied data, not deployment
routing or evidence that unlabeled outcomes are random. It does not select,
rank, optimize or recommend cutoffs, tune configuration, call a provider, or
mutate data. It implements only this reporting slice of the source idea, not
`decide.ask`, distillation, journal joining or automatic threshold tuning.

## Acceptance tests

`tests/test_calibration.py` exercises known bins, exact question isolation, unknown-label
coverage, duplicate/mismatch refusals, strict bounded parsing, rounding,
deterministic JSON/text CLI output and unchanged input hashes/mtimes. Threshold
cases cover inclusive equality/endpoints, all-escalated nulls, high-confidence
unknown labels, question isolation, reordered/duplicate arguments, the argument
bound, strict refusals with empty stdout before input reads, and default output
compatibility.
The tests and CLI require only Python's standard library.
