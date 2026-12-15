# Offline Noul screen comparison

Compare caller-supplied thresholds on explicit local labeled records. This is a
descriptive evaluation of the [cheap Noul screen idea](../../docs/ideas/typed-decisions-system-one.md#2-patterns-the-sdks-provide),
not a live gate. A hypothetical call occurs iff raw `p_true_millionths >= threshold`.
Do not substitute confidence `max(p, 1-p)`: it loses the direction of the statement.
The statement/question must mean that the expensive call is needed; labels are
caller-owned reference judgments, not model confidence or inferred outcomes.

## Input and invocation

Each UTF-8 JSONL line is exactly one object with exactly these four fields:

```json
{"case_id":"case-1","question":"needs-expensive-call","p_true_millionths":900000,"should_call":true}
```

- `case_id`: globally unique string in this input (including across questions).
- `question`: independent grouping key, not pooled with other questions.
- Both names: 1..256 Unicode scalar characters, no U+0000..U+001F controls.
- `p_true_millionths`: integer 0..1000000 inclusive; booleans are not integers.
- `should_call`: `true`, `false`, or `null` (unknown). Never inferred from p.

```sh
python3 tools/noul-screen/report.py --input /absolute/path/cases.jsonl \
  --threshold 800000 --threshold 900000 --format json
python3 tools/noul-screen/report.py --input /absolute/path/cases.jsonl \
  --threshold 800000 --format text
```

One regular file is explicitly required; no stdin, directory discovery, journals,
URLs, provider calls, grants, effects, subprocesses, or spend estimates. No
threshold default, automatic selection, ranking, or recommendation. Supply 1..32
unique integer thresholds (0..1000000 inclusive) with repeated `--threshold`.
Input files are opened read-only; only the complete report is written to stdout.
Invalid input/arguments exit 2 with empty stdout and a stderr diagnostic. `--help`
is the ordinary successful argparse help path.

## Output and denominators

JSON has `report_version: 1`, `scale: 1000000`, and `questions`, sorted by question.
Each question has `sample_count` and `thresholds`, sorted numerically. JSON keys
are sorted, compact, ASCII escaped, with one trailing newline. Text uses the same
counts/rates and escapes question names. Input order, field order, and threshold
argument order do not affect either format. Empty input yields no question rows.

Each threshold row reports:

| Field | Definition |
|---|---|
| `call_count`, `skip_count` | All hypothetical decisions, including unknown labels |
| `labeled_count`, `unknown_count` | Known true/false labels versus null |
| `labeled_call_count`, `labeled_skip_count` | Known-label decisions only |
| `should_call_count`, `should_skip_count` | True and false label counts |
| `coverage_millionths` | labeled / sample count |
| `false_skip_count` | skipped despite a true label |
| `unnecessary_call_count` | called despite a false label |
| `false_skip_rate_millionths` | false skips / should-call count |
| `unnecessary_call_rate_millionths` | unnecessary calls / should-skip count |
| `accuracy_millionths` | (labeled - false skips - unnecessary calls) / labeled |

All rates are integer millionths rounded to nearest, ties upward. Undefined
(zero denominator) rates are JSON/text `null`, not zero. Unknown labels affect
call/skip and coverage only; they never enter correctness denominators. These
are descriptive sample results, not an assertion of deployment safety.

At threshold 800000, `(900000,true), (800000,false), (799999,true),
(100000,false), (850000,null)` yields 3 calls, 2 skips, 4 labeled, 1 false skip,
1 unnecessary call, coverage 800000, accuracy 500000, and both error rates 500000.

## Bounds and tests

Hard limits: 8 MiB input bytes (including newlines/whitespace), 4096 bytes per
line, 10000 records, 128 distinct questions, 32 thresholds. A bounded read uses
one sentinel overflow byte; byte/line/record limits are checked before JSON
parsing or retaining the next record. A regular-file size check rejects oversized
files before reading, and cumulative checks still apply if a file grows. Blank
lines, duplicate keys/IDs, missing/unknown fields, invalid UTF-8/scalars, floats,
NaN/Infinity and out-of-range values are refused. No partial result is emitted
if a later line fails. The report has at most 128 x 32 threshold rows.

Run the self-contained standard-library suite:

```sh
PYTHONDONTWRITEBYTECODE=1 python3 -m unittest discover -s tools/noul-screen -p test_report.py -v
```

Named regressions cover raw probability equality/endpoints, question isolation,
unknown denominators, reordered CLI determinism, preallocation refusals, late
failure atomicity, immutable inputs and network/subprocess traps.
