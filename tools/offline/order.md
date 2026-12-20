# Offline paired-order Choice report

Run with Python 3 (stdlib only):

```sh
python3 -B -m tools.offline decision order recorded.jsonl
python3 -B -m unittest tools.offline.tests.test_order -v
```

This consumes caller-supplied recorded evaluations, not a provider endpoint. It
never invokes a model, ranks candidates, tunes thresholds, infers ground truth,
executes choices, or changes caller-owned legality or authority. Counts describe
only the supplied cases; they are not calibrated confidence or evidence of live
model performance. This bounded tool does not complete the broader typed-decisions
idea. It is independent of [decision eval](eval.md) and [decision composite](composite.md).

## Input contract

Input is UTF-8 JSON Lines, one object per physical line. Each object has exactly
these five fields (duplicate JSON keys and unknown fields are refused):

```json
{"case_id":"example","order":"original","candidates":["keep","discard"],"expected":"keep","choice":"keep"}
{"case_id":"example","order":"reversed","candidates":["discard","keep"],"expected":"keep","choice":"discard"}
```

- Each case has exactly one `original` and one `reversed` record. Records may be
  interleaved or arrive in either order; case IDs must uniquely identify the same
  caller-controlled evaluation context. The tool cannot verify that context.
- Candidate arrays contain 2..255 unique identities. The reversed array must be
  exactly the original array reversed, not merely the same set or a permutation.
- `expected` is the caller-supplied expected legal identity, identical in both
  records. Both `expected` and `choice` must belong to that record's candidates.
  Legality and truth are supplied assertions, not independently verified here.
- Case IDs, candidates, expected and choice are nonempty Unicode-scalar strings,
  at most 256 UTF-8 bytes each. Equality is exact and case-sensitive, with no
  Unicode normalization. Lone surrogate escapes and invalid UTF-8 are refused;
  valid supplementary-plane characters are accepted.
- Limits: 8 MiB total raw input, 64 KiB per physical line, 20,000 records
  (at most 10,000 complete cases). Limits include line endings and whitespace.
  The final newline is optional; blank lines are invalid. Empty input is valid.
  Reads request at most the remaining byte budget plus one refusal byte and at
  most the line budget plus one. Each line's bytes and the record count are
  checked before JSON decoding/materialization; retained data is bounded by
  these limits. Nested/malformed JSON and non-JSON constants are refused.

Files are opened in binary read-only mode, never rewritten. Successful output is
one deterministic compact JSON object on stdout (sorted keys, exact integers,
no timestamps or input paths). On invalid input or a file error, exit status is
2, stderr has a diagnostic, and stdout is empty: no partial report is emitted.
Input contents and modification time are unchanged; OS access times may change.

## Metrics

Every metric has exact integer `numerator` and `denominator` fields; the
denominator is the number of complete paired cases, not the number of records.
For empty input all metrics are `0/0`, meaning undefined, not zero accuracy.
`case_count` and `record_count` are also reported.

- `original_accuracy`: original choice equals expected.
- `reversed_accuracy`: reversed choice equals expected.
- `worse_order_accuracy`: both orders choose expected. This scores the worse
  binary pick **per case** and then sums, rather than taking the minimum of the
  two aggregate accuracies (which could conceal complementary failures).
- `disagreement_count`: the two choices have different semantic identities.
- `position_following_count`: choices differ in identity but have the same
  zero-based candidate index in both orders. This includes first-position and
  last-position following. An unchanged middle candidate in an odd-sized menu
  is not counted. This is an observed pattern, not a causal diagnosis of bias;
  disagreements at different indices are not counted as position-following.

For the example above, original accuracy is `1/1`, reversed and worse-order
accuracies are `0/1`, and disagreement and position-following are both `1/1`.
