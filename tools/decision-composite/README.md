# Offline atomic decision comparison

`report.py` composes caller-normalized atomic Score and Noul answers using an
explicit, fixed weighted mean. It is a standalone Python standard-library tool,
not a provider response parser or runtime/SDK integration. It does not call a
provider, tune weights, select or execute an action, or establish legality,
authorization, confidence, calibration, or safety. A high rank means only a high
weighted total under the supplied config. Input kinds are caller declarations;
the tool cannot verify how the caller obtained or normalized the values.

This implements the offline comparison portion of the [atomic composition
pattern](../../docs/ideas/typed-decisions-system-one.md#2-patterns-the-sdks-provide).
Unlike `decision-eval`, it does not score chosen labels against correctness;
unlike `calibration`, it does not bin confidence or derive thresholds.

## Input

Supply a UTF-8 JSON config with exactly one top-level `questions` object. Question
names have explicit `kind` (`score` or `noul`), integer `weight` (0..1,000,000), and
`orientation` (`higher` or `lower`). There must be 1..64 questions and at least one
positive weight. There are no inferred/default weights or orientations.

Example `config.json`:

```json
{"questions":{"quality":{"kind":"score","weight":3,"orientation":"higher"},"fit":{"kind":"noul","weight":1,"orientation":"higher"}}}
```

Supply UTF-8 JSONL with one candidate per line, exactly the fields `case_id`,
`candidate_id`, and `answers`. Each answers object must contain exactly the
configured question names, including zero-weight questions. Every answer is an
integer millionths value in 0..1,000,000, inclusive; this applies equally to Score
and Noul. Score levels/distributions and provider floating-point probabilities
must be normalized by the caller before input. Booleans, fractional numbers,
exponents, NaN, infinities, duplicate JSON keys at any depth, extra/missing fields,
blank lines and duplicate `(case_id, candidate_id)` pairs are refused. The same
candidate ID may appear in different cases.

Example `records.jsonl`:

```jsonl
{"case_id":"demo","candidate_id":"A","answers":{"quality":800000,"fit":200000}}
{"case_id":"demo","candidate_id":"B","answers":{"quality":600000,"fit":900000}}
```

All IDs and question names use 1..128 ASCII characters from `A-Z a-z 0-9 _ . : -`.
The config is bounded to 64 KiB, JSONL to 4 MiB and 10,000 records, with at most
1,000 cases and 256 candidates per case. A single candidate is a valid descriptive
comparison. A final LF is optional; CRLF works. Invalid input refuses the entire
report, not just the invalid case. No partial results go to stdout.

## Run and interpret

```sh
PYTHONDONTWRITEBYTECODE=1 python3 tools/decision-composite/report.py records.jsonl --config config.json
# Or stream JSONL via stdin:
PYTHONDONTWRITEBYTECODE=1 python3 tools/decision-composite/report.py - --config config.json < records.jsonl
```

The CLI reads inputs without modifying them and writes one deterministic JSON
report to stdout. Validation/I/O errors produce a diagnostic on stderr and exit
2; success exits 0. It creates no output files. Neither input is executed.

For each answer, `higher` uses the supplied value and `lower` uses
`1,000,000 - value`. The exact integer numerator `weighted_total` is the sum of
`weight * oriented_value`. `weight_sum` is the shared denominator; `scale` is
1,000,000. `rounded_millionths` is the mean rounded half up using integer arithmetic.
Example B has total 2,700,000 and mean 675,000; A has total 2,600,000 and mean
650,000. Only exact totals determine descending rank, never rounded means.

Cases display lexically. Within a case, candidates display by descending exact
total, then lexical ID solely for stable display. Exact ties share the same
competition rank (for example 1, 1, 3); lexical order never breaks a tie or selects
an action. Different exact totals can round to the same displayed millionths and
still have different ranks. Cases are independent, without cross-case ranking.
The output has no winner, chosen action, or execution instruction.

## Regression tests

```sh
PYTHONDONTWRITEBYTECODE=1 python3 -m unittest discover -s tools/decision-composite -p test_report.py -v
```

Named tests cover the known 3:1 Score/Noul result, lower orientation/endpoints,
unrounded ranking, exact ties, half-up rounding, strict schema and numeric types,
zero weights, duplicate keys and identities, byte/count bounds, case isolation,
permutation determinism, input immutability and CLI refusal without partial output.
The CLI test installs a process audit hook that terminates on network/process
launch attempts; all regression inputs are synthetic and require no provider.
