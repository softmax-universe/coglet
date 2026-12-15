# Caller-owned paired-order Choice collection

`PairedChoice(caseID, snapshot, menu, expected, ask)` runs a supplied synchronous
callback with the original labels, then their exact reversal. It passes the same
snapshot value to both calls. The snapshot is caller-owned and shallow-copied;
keep all referenced state stable for the whole call. Labels are fresh copies:
callback mutations cannot alter the menu, the second question or output records.

Calling this opt-in helper explicitly authorizes up to two callback calls.
The caller must authorize and account for any provider disclosure, grants, quota
and spend in that callback. The helper itself has no provider integration,
credentials, network, retries, fallback, clock, randomness, or automatic spend.
It cannot undo callback effects or costs. Existing SDK paths remain unchanged.

Both answers pass through `DecisionMenu.Select` at threshold zero before either
record is returned. This validates the complete millionths distribution, choice
and confidence; confidence does not filter evaluation cases. Any invalid input,
malformed answer or callback error returns nil records and an error, stopping
immediately without retry. Callback error text is not copied into diagnostics.
A panic is not recovered. No action is executed and no authority is granted.

The two returned `PairedChoiceRecord` values have exactly the five JSON fields
accepted by the [offline decision-order reporter](../../tools/decision-order/README.md):
`case_id`, `order`, `candidates`, `expected`, `choice`. Encode each with
`json.Encoder.Encode` for JSONL. No snapshot, answer distribution or confidence
is retained in those records. See the executable `ExamplePairedChoice` for a
complete local example; it performs no real provider calls.

The collector applies the reporter's stricter nonempty valid UTF-8 identity
limit of 256 bytes (the ordinary decision menu permits 1024), 2..255 distinct
candidates, exact expected membership, and the 64 KiB encoded line limit including
newline. Unicode labels are compared byte-for-byte without normalization.
JSON escaping can make an otherwise legal label array exceed the line cap;
that is refused before either callback. No probabilities/scoring are cloned here.

The caller owns expected truth and current legality, stable snapshots, unique
case IDs across the dataset, privacy of labels/IDs, record publication and the
reporter's aggregate limits of 8 MiB and 20,000 records. Returned data is mutable;
keep it unchanged when publishing. A successful pair is evidence only of valid
supplied evaluations, not live model accuracy, calibration or order robustness.

Run acceptance tests from this directory:

```sh
go test . -run '^(TestPairedChoice|ExamplePairedChoice)' -count=1
```

Run the existing reporter tests from the repository root:

```sh
python3 -m unittest discover -s tools/decision-order -p 'test_*.py' -v
```
