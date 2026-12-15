# Offline paired-order decision evaluator

A Python 3 standard-library-only local CLI for explicitly supplied decision
records. Implements the [order-robust scoring idea](../../docs/ideas/typed-decisions-system-one.md#2-patterns-the-sdks-provide):
score each case by its worse pick across both option orders, not its average or
best pick. Stable labels, not presentation indices, identify candidates.

This is an optional offline tool, not a guest SDK, new wire capability, provider
integration or provider qualification. It does not ask a model, execute actions,
retry, inspect credentials, read a live journal, or access the network. The caller
owns collecting records, ground truth, legality, grants, confidence routing and
all effect execution. A passing report is not evidence of any of those checks.

## Input and usage

Save these two lines as `paired.jsonl`:

```jsonl
{"case_id":"route-1","order":"forward","candidates":["baseline","escalate"],"correct":"baseline","choice":"baseline"}
{"case_id":"route-1","order":"reverse","candidates":["escalate","baseline"],"correct":"baseline","choice":"escalate"}
```

Run from the repository root (Python 3.9+):

```sh
python3 tools/decision-eval/report.py paired.jsonl
python3 tools/decision-eval/report.py paired.jsonl --format text
python3 tools/decision-eval/report.py - < paired.jsonl
```

Text output for this example:

```text
complete_pairs: 1
records: 2 (forward=1, reverse=1)
worse_correct_cases: 0/1
disagreements: 1
case "route-1": worse_correct=0 disagreement=1 choices={"forward": "baseline", "reverse": "escalate"}
```

Each UTF-8 JSONL record has exactly these fields:

- `case_id`: stable case label shared by both records.
- `order`: exactly `forward` or `reverse`, once each per case.
- `candidates`: at least two distinct stable string labels, in presentation order.
  The reverse list must be the exact reversal of the forward list. More than two
  candidates are supported; arbitrary shuffles or identical orders are refused.
- `correct`: one offered label for the correct candidate, identical across the pair.
- `choice`: the offered label actually selected in this presentation, not an index.

All labels are nonempty strings of at most 128 Unicode scalar values and cannot
consist only of whitespace. Surrogate code points (including escaped JSON lone
surrogates) are refused. Valid Unicode labels are compared exactly, without
normalization; composed and decomposed spellings remain distinct identities.
Empty inputs, blank lines, unknown fields, duplicate keys at any depth,
nonfinite numbers (including exponent overflow), invalid JSON
and invalid UTF-8 are refused. CRLF and an optional final newline are accepted.

## Scoring, coverage and refusal

JSON (the default) contains `cases` sorted by case label and a `summary`:

- `records`, `cases`, `complete_pairs`, `forward_records`, `reverse_records`
  explicitly report complete input coverage. Every accepted case has two records;
  missing or duplicate records are errors, not omitted cases.
- Each case contains label-aligned `choices`, per-order Boolean `correctness`,
  Boolean `worse_correct` (the minimum of the two correctness values), and
  Boolean `disagreement` (the chosen labels differ).
- `worse_correct_cases` counts cases correct in both orders; `worse_accuracy`
  divides this count by the total complete cases. One correct plus one incorrect
  scores zero. `disagreements` counts differing choices, even if both are wrong.

The entire input is validated before stdout receives anything. Incomplete pairs,
changed candidate sets/order, mismatched truth, duplicate case/order or unoffered
choices return exit status 2 with an error on stderr and no partial report.
Successful reports return 0. Errors do not echo record contents. JSON keys and
case ordering are deterministic; text labels are JSON-escaped. Reordering input
records does not change the output. Reports contain no timestamps or local paths.

Input is capped at 4 MiB and 10,000 records (5,000 complete cases). The reader
requests at most the byte cap plus one byte, then counts LF-delimited records
before UTF-8 decoding, splitting, or JSON object materialization. Blank lines
count toward that guard and are subsequently rejected. The fixed byte cap also
bounds label arrays and record size; there is no unbounded streaming accumulation.
Files are opened read-only and remain byte-identical, including on refusal.
Only the explicitly named file (or stdin) is read, and only stdout/stderr written.

## Tests

```sh
python3 -m unittest discover -s tools/decision-eval -p test_report.py -v
```

Named acceptance tests: `test_worse_pick_scoring`, `test_label_alignment`,
`test_refuse_unpaired_or_mismatched_cases`, `test_non_scalar_labels_refused`,
`test_unicode_scalar_labels_preserve_exact_identity`, `test_strict_bounded_input`, and
`test_no_network_or_input_mutation`. They exercise the CLI, label alignment,
worst-case aggregation, deterministic reports, pre-parse byte/record guards,
strict parser refusals, network/process-call traps, and unchanged input bytes.
