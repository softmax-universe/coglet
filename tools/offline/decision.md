# Decision reports

These reports implement parts of the [typed decision evaluation ideas](../../docs/ideas/typed-decisions-system-one.md).
Supply normalized records, stable identities and external labels. Results describe the sample.
The tool never infers truth, verifies legality, executes a choice, recommends a threshold or calls a provider.

Run the examples from the repository root. Each JSONL line must contain one UTF-8 object
with exactly the fields shown. LF and CRLF work and the final LF is optional.
Blank lines, duplicate keys at any depth, nonfinite numbers and invalid Unicode fail.
Identities compare exactly, including case and Unicode spelling. Limits include whitespace
and line endings. The CLI checks byte and record limits before parsing excess records.
It exits 2 on invalid input or read failure, with diagnostics on stderr and no partial stdout.
Keep reports private because they can repeat input identities and hashes.

| Report | Input | Maximum bytes | Line cap | Record cap | Empty allowed |
| --- | --- | --- | --- | --- | --- |
| box | Regular file or `-` | 4 MiB | 16 KiB | 10,000 | No |
| calibration | Two regular files | 8 MiB each | 16 KiB | 100,000 each | Yes |
| composite | File or `-`, plus config | 4 MiB plus 64 KiB config | Total cap | 10,000 | No |
| eval | File or `-` | 4 MiB | Total cap | 10,000 | No |
| order | File | 8 MiB | 64 KiB | 20,000 | Yes |
| noul-screen | Regular file | 8 MiB | 4 KiB | 10,000 | Yes |

Use `-` for stdin where supported. JSON is the default. Calibration, eval and noul-screen
also accept `--format text` with JSON-escaped labels. Millionths are integers in 0..1,000,000.
Booleans, decimal points, signs on CLI thresholds, numeric strings in JSON and exponents
cannot substitute for integers. Supply at most 32 threshold arguments per sweep, each
1..7 ASCII digits. Calibration and box sort and deduplicate cutoffs. Noul requires distinct
cutoffs. Rounded millionths use nearest integer with ties upward.

## Box

```sh
python3 -m tools.offline decision box boxes.jsonl --confidence-threshold-millionths 800000 --confidence-threshold-millionths 900000 --iou-threshold-millionths 500000
```

```jsonl
{"record_id":"example-1","width":100,"height":80,"ground_truth":[0,0,10,10],"prediction":{"status":"predicted","box":[0,0,5,10],"confidence_millionths":800000}}
```

- Each `record_id` uniquely identifies a labeled observation. Use 1..128 Unicode scalars,
  excluding C0 controls, DEL and whitespace-only strings.
- Image dimensions are integers in 1..2,147,483,647. Each box has half-open integer pixel
  edges `[left, top, right, bottom]` from the top left, with `0 <= left < right <= width`
  and `0 <= top < bottom <= height`. No clipping or scaling occurs. Touching edges give
  zero intersection. JSON integers have at most ten digits excluding a minus sign.
- Every row requires ground truth. Supply a prediction as shown, `{"status":"abstained"}`
  for abstention, or `null` for missing. Images are never read.

The report includes raw SHA-256, bytes and record count, counts of predicted, abstained
and missing observations, and intersection over union (IoU) by sorted record ID.
Absent predictions have null IoU. Each routing row selects predictions with confidence
at least the cutoff. Coverage divides selected by all observations. Low confidence,
abstention and missing predictions all count toward `not_selected`. A selected prediction
succeeds when IoU meets the required IoU threshold, including equality. Threshold zero
accepts disjoint boxes. Failures equal selected minus successes.

IoUs and rates are reduced `numerator`/`denominator` fractions. Consumers need arbitrary
precision for aggregate denominators. Python's decimal digit guard is relaxed only during
serialization of validated results. The example scores IoU 1/2 and succeeds at 800000.
At 900000 the selection is empty, so success rate and mean selected IoU are both null.

## Calibration

```sh
python3 -m tools.offline decision calibration --decisions decisions.jsonl --outcomes outcomes.jsonl --threshold-millionths 800000
```

Supply one decision per answered question and at most one outcome per decision.
These examples belong in separate files in that order.

```jsonl
{"decision_id":"call-1/route","question":"face.route.v1","confidence_millionths":800000}
{"decision_id":"call-1/route","question":"face.route.v1","correct":true}
```

Both names have 1..256 Unicode scalars. Use a distinct ID for every decision and
version question names when meanings change. Even null outcomes must match a decision
ID and question. `correct` accepts true, false or null. Null and absent outcomes are unknown.

Version 1 reports use scale 1,000,000 and sort questions independently. Each has ten
100,000-wide confidence bins, lower bound inclusive and upper bound exclusive except
that the last includes 1,000,000. For each question and bin, sample count includes
unknowns, missing count equals sample minus labeled, coverage is labeled/sample and
observed accuracy is correct/labeled. Empty input has no questions.

Bin means use labeled confidence only. Calibration error is the absolute difference
between exact mean confidence and accuracy. Expected calibration error weights bin
errors by labeled count using unrounded sums. At 800000 true and 850000 false the mean
is 825000, accuracy 500000 and error 325000. Adding an unknown at 890000 changes
coverage to 666667 and leaves all three statistics unchanged.

Only supplied cutoffs add `thresholds` rows. Confidence at or above the cutoff counts
as acted, everything else as escalated. The report splits acted decisions into labeled
and unknown, computes acted label coverage over all acted decisions and acted accuracy
over labeled acted decisions. Zero denominators give JSON `null` or text `unknown`.
An unlabeled nonempty subset has zero coverage and undefined accuracy.

## Composite

```sh
python3 -m tools.offline decision composite records.jsonl --config config.json
```

Use a UTF-8 JSON config with 1..64 questions. Each needs kind `score` or `noul`,
orientation `higher` or `lower`, and integer weight 0..1,000,000. At least one weight must be positive.

```json
{"questions":{"quality":{"kind":"score","weight":3,"orientation":"higher"},"fit":{"kind":"noul","weight":1,"orientation":"higher"}}}
```

```jsonl
{"case_id":"demo","candidate_id":"A","answers":{"quality":800000,"fit":200000}}
{"case_id":"demo","candidate_id":"B","answers":{"quality":600000,"fit":900000}}
```

IDs and question names use 1..128 characters from `A-Z a-z 0-9 _ . : -`. Supply a unique
case/candidate pair per row, up to 1,000 cases with 1..256 candidates each. Include every
configured answer in millionths, even for zero weights. Normalize provider values first.

For `higher` use the value directly. For `lower` subtract it from 1,000,000.
`weighted_total` sums weight times oriented value. Divide by `weight_sum` to obtain
`rounded_millionths`. B ranks first with 2,700,000 (675000), A second with 2,600,000
(650000). Cases display lexically. Each ranks candidates by descending exact totals.
Exact ties share competition rank (1, 1, 3), with lexical ID for display only.

## Eval

```sh
python3 -m tools.offline decision eval paired.jsonl --format text
```

```jsonl
{"case_id":"route-1","order":"forward","candidates":["baseline","escalate"],"correct":"baseline","choice":"baseline"}
{"case_id":"route-1","order":"reverse","candidates":["escalate","baseline"],"correct":"baseline","choice":"escalate"}
```

Both paired reports require exactly one row per order per case, in any input order.
Offer at least two distinct labels, exactly reversed in the second presentation.
Truth must agree across rows. Both truth and choice must be offered labels.
Eval labels including case IDs have 1..128 Unicode scalars and cannot be whitespace-only.

JSON lists sorted cases, chosen labels and correctness by order. The summary counts
records, complete cases and each order. A case earns `worse_correct` only if both choices
are correct. `worse_accuracy` divides such cases by all pairs. Different choices count as
disagreement even when both are wrong. The example scores zero with one disagreement.

## Order

```sh
python3 -m tools.offline decision order recorded.jsonl
```

```jsonl
{"case_id":"example","order":"original","candidates":["keep","discard"],"expected":"keep","choice":"keep"}
{"case_id":"example","order":"reversed","candidates":["discard","keep"],"expected":"keep","choice":"discard"}
```

Use the [pairing rules](#eval) with `original`, `reversed` and `expected`. Here each
identity occupies 1..256 UTF-8 bytes and each menu has 2..255 candidates.

Output includes case and record counts. Each metric gives an integer numerator over
all complete cases, including undefined 0/0 for empty input. Original and reversed
accuracy count correct choices in each order. Worse-order accuracy counts cases
correct in both. Disagreement counts differing choices. Position following requires
different choices at the same zero-based index. An unchanged middle choice never
counts. The example gives 1/1, 0/1, 0/1, 1/1 and 1/1 respectively.

## Noul screen

```sh
python3 -m tools.offline decision noul-screen --input cases.jsonl --threshold 800000 --threshold 900000
```

```jsonl
{"case_id":"case-1","question":"needs-expensive-call","p_true_millionths":900000,"should_call":true}
```

Use globally unique case IDs and up to 128 questions. Both names have 1..256 Unicode
scalars without C0 controls. Supply one or more thresholds. Call when raw probability
meets or exceeds the threshold. Using max(p, 1-p) loses direction. `should_call` is
an external true, false or null label.

Version 1 reports sort questions and thresholds and use scale 1,000,000. Empty input
has no rows. Call and skip counts include unknowns. Coverage divides labeled by all
samples. Each row also counts labeled calls and skips, true and false labels, unknowns,
false skips (skipped true) and unnecessary calls (called false). Error rates divide
false skips by true labels and unnecessary calls by false labels. Accuracy divides
labeled decisions minus both errors by labeled decisions. Undefined rates are `null`
in both formats.

At 800000, the sample `(900000,true), (800000,false), (799999,true), (100000,false),
(850000,null)` gives 3 calls, 2 skips, coverage 800000 and accuracy 500000. Each error
occurs once and has rate 500000.
