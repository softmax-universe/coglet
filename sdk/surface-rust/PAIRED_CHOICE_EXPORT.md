# Recorded paired Choice export

`paired_choice_export` is a local file-to-JSONL example using the shipped
`paired_choice_eval::{RecordedChoice, ChoicePair, collect}` (the collector is
named `collect`, not `collect_pairs`). It does not call a model/backend, execute
candidates, read credentials, or dispatch work. The caller owns legal candidate
IDs, correct labels and the original input bytes excluding menu order. Current
freshness, grants and effect checks remain the caller's responsibility.

From the repository root, save this synthetic fixture as `pairs.json`:

```json
[
  {
    "correct": "wait",
    "forward": {
      "case_id": "case-1",
      "input": [0, 255, 10, 128],
      "candidates": ["wait", "go"],
      "answer": {
        "choice": "wait",
        "confidence": 0,
        "probabilities": [["go", 500000], ["wait", 500000]]
      }
    },
    "reverse": {
      "case_id": "case-1",
      "input": [0, 255, 10, 128],
      "candidates": ["go", "wait"],
      "answer": {
        "choice": "go",
        "confidence": 0,
        "probabilities": [["wait", 500000], ["go", 500000]]
      }
    }
  }
]
```

```sh
cargo run --locked -q -p coglet-surface-rust --example paired_choice_export -- pairs.json \
  | python3 -B -m tools.offline decision eval -
cargo test --locked -p coglet-surface-rust --test paired_choice_export_command
```

The fixture has one complete pair, one disagreement and worse accuracy 0.0.
Both valid confidence-zero tied picks are preserved, not replaced with an argmax
or fallback. Confidence is not claimed to be calibrated; the report does not
claim to reduce bias. This is not the separate Choice/Score calibration collector
and does not complete the broader typed-decisions idea.

## Local input and limits

The single argument is a regular input file containing one nonempty JSON array
of complete pairs. Every field shown above is required. Unknown and duplicate
object fields, trailing data, missing/null fields, malformed answers and numbers
outside their integer ranges refuse the entire batch. An answer must be a
recorded successful Choice object, not a provider response or error string.
Confidence and distribution masses use integer millionths; input array elements
are integers 0..255, preserving arbitrary original bytes without UTF-8 decoding
or normalization. No optional private context field is accepted. Do not put
private text into IDs: case/candidate/correct/choice labels are deliberately
public report data.

The file is capped at 4 MiB, read through a limit even if it grows. Serde's
nesting limit remains enabled. There are at most 5,000 pairs, at most 255
candidate IDs and probability entries per presentation. The SDK enforces 2..255
unique legal candidates, complete distributions summing to 1,000,000, valid
choices/truth, labels of 1..128 Unicode scalars (not whitespace-only), exact
case/input equality, exact reversed menu identity and unique case IDs. It also
caps total original input bytes (both presentations counted) and JSONL output
independently at 4 MiB. These fixed limits bound decoding, projection and SDK
collection work; no collection algorithm is duplicated in the executable.

Both menus must be supplied, not automatically reversed. Probability entries
may be in any order. The choice is an ID, never a position. Pair order is
caller-owned; original bytes and labels are never rewritten. Only the existing
five report fields (`case_id`, `order`, `candidates`, `correct`, `choice`) leave
the process on stdout; original inputs, confidence and distributions do not.
The input file is opened read-only and remains unchanged on success or refusal.

The full finite batch is validated and collected before writing any stdout.
Invalid input exits nonzero with empty stdout and the content-free stderr
`paired_choice_export: refused`. As with any stdout CLI, a downstream I/O failure
can interrupt delivery of an already valid batch; there is no rollback of bytes
already read by a consumer. Use shell pipeline failure handling if you need the
exit status of both exporter and reporter. No output file is overwritten by the
example itself.

The command tests exercise a real exporter subprocess piped into the existing
Python reporter, reordered identity and Unicode, mismatched pair bindings,
invalid-last-pair atomicity, finite bounds/strict decoding, and unchanged inputs.
