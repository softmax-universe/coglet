# Recorded host Score results (offline)

`ScoreScale.SelectRecordedScore(result, name, backendErr, threshold)` consumes
explicitly supplied JSON bytes in the host `result_json` shape from
[`decide.rs`](../../crates/coglet-llm/src/decide.rs). It selects one named Score
answer and composes the existing `ScoreScale.Select` policy. It does not read a
journal, discover files, call a provider, spend money, or execute an action.

The host envelope is `answers` plus `usage`, not a provider response or a journal
wrapper. There is no request ID. The caller must retain the original request and
its ordered levels and independently establish correlation, freshness, legality,
consent and grants before using a result. Successful selection establishes none
of those facts. Do not infer authority from labels or confidence.

## Public integration

The executable `ExampleScoreScale_SelectRecordedScore` in
[`recorded_score_test.go`](recorded_score_test.go) uses only an inline local
fixture. Run it without credentials or network access:

    cd sdk/surface-go
    go test -run ExampleScoreScale_SelectRecordedScore -v .

Equivalent application code (after the caller's request/freshness checks):

```go
scale, err := surface.NewScoreScale([]string{"later", "now"})
if err != nil {
    return err
}
selection := scale.SelectRecordedScore(recordedHostBytes, "urgency", backendErr, 750000)
ordinal, label, ok := selection.Level()
if !ok {
    // Keep the application's explicit safe baseline; inspect selection.Reason().
    return nil
}
// Use ordinal and label in local policy. Check current authority separately
// before any effect. The helper does not perform one.
_, _ = ordinal, label
```

`recordedHostBytes` must be the caller-supplied result object, for example:

```json
{"answers":{"urgency":{"kind":"score","score":1,"probabilities":{"later":800000,"now":200000},"confidence":750000}},"usage":{"input_tokens":42,"cost_microunits":3}}
```

Ordinal 1 selects `now` even though `later` has the greater probability. A tie
also does not replace the ordinal. The complete distribution must cover the
exact original labels and sum to 1,000,000; confidence equal to the threshold
selects. There is no sorting or Unicode normalization.

## Refusal and reader limits

Existing policy precedence is retained: invalid scale, invalid threshold,
backend error, malformed/missing answer, then low confidence. Refusals expose no
selected level. Backend failure is supplied via `backendErr`, not fabricated
success JSON. The zero-value scale refuses.

This local reader caps input at 1 MiB before tokenization. It bounds encoded
strings at 6,144 bytes before decoder allocation, decoded keys/strings at 1,024
UTF-8 bytes, objects at 255 members, depth at 8 and values at 65,536. An accepted
envelope has 1..64 named answers; a distribution has the original 2..255 labels.
These are SDK reader limits, not new protocol or ABI constraints. No input bytes,
scale or caller-owned value is modified or retained; callers must not mutate
inputs concurrently.

Token-level duplicate detection covers every object, including escaped keys and
unrelated answers. Trailing data, arrays, nulls, booleans, floats, exponent
notation, unsigned integer overflow, invalid UTF-8 and unpaired surrogates refuse.
Integers are parsed from `json.Number`, never rounded through `float64`. Usage
fields accept the full `uint64` range; probabilities/confidence accept only
0..1,000,000. Unknown/missing fields in the envelope, usage and selected Score
answer refuse. Unselected answers are bounded and structurally checked, not
semantically validated or authorized; this is not a whole-result validator.

Acceptance commands:

    go test -run RecordedScore -v .
    go test ./...

This is a narrow SDK composition slice of
[the broader typed-decisions idea](../../docs/ideas/typed-decisions-system-one.md),
which remains open. It changes no transport, host serializer, spec or grants.
