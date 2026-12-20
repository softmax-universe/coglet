# Recorded host Score, offline

Import `coglet_surface.recorded_score` directly; nothing is re-exported or
activated by default. This bridges the existing host JSON result bytes from
`Journal.replay_bytes` in `crates/coglet-llm/src/decide.rs` to the existing
`ScoreScale` policy. It is not a new wire format, transport, guest SDK, backend,
or weighted-score helper. Integer probabilities/confidence use millionths;
score is the recorded zero-based ordinal, never inferred from argmax.

## Executable example

Run this Python block offline from the installed SDK environment (for example,
`cd sdk/surface-python` then `uv run --locked python`). The SDK test executes this
exact public block. Production callers supply their retained `replay_bytes`
output rather than constructing a new envelope.

```python
from coglet_surface.decision import Escalation, EscalationReason
from coglet_surface.recorded_score import decode_recorded_score, select_recorded_score
from coglet_surface.score import ScoreAnswer, ScoreResult, ScoreScale

# Exact compact/sorted result_json serializer shape, no request ID.
recorded = b'{"answers":{"risk":{"confidence":800000,"kind":"score","probabilities":{"high":500000,"low":500000},"score":1}},"usage":{"cost_microunits":4,"input_tokens":23}}'
levels = ['low', 'high']  # caller's original request order, NOT JSON map order
scale = ScoreScale(levels)
answer = decode_recorded_score(recorded, question='risk', scale=scale)
assert answer == ScoreAnswer(1, {'high': 500000, 'low': 500000}, 800000)
selected = select_recorded_score(recorded, question='risk', scale=scale, threshold=800000)
assert selected == ScoreResult(1, 'high', 800000)
assert select_recorded_score(recorded, question='risk', scale=scale, threshold=900000) == Escalation(EscalationReason.LOW_CONFIDENCE)
assert select_recorded_score(recorded, question='missing', scale=scale, threshold=0) == Escalation(EscalationReason.INVALID_ANSWER)
assert select_recorded_score(RuntimeError(), question='risk', scale=scale, threshold=0) == Escalation(EscalationReason.BACKEND_ERROR)
assert levels == ['low', 'high']  # no mutation; no effect has been executed
```

## Contract and limits

`decode_recorded_score(recorded, *, question, scale)` returns a fully validated
`ScoreAnswer` or an `Escalation` with no partial selected result.
`select_recorded_score(recorded, *, question, scale, threshold)` composes decoding
with `ScoreScale.select`. Equality with the threshold succeeds. A tied
distribution is valid, confidence need not equal selected probability, and the
recorded ordinal is retained even when another level has higher probability.
`decode_recorded_score` alone does not apply a confidence threshold.

Invalid caller configuration raises `ValueError` as in the existing SDK;
malformed/missing records return `INVALID_ANSWER`, valid below-threshold records
return `LOW_CONFIDENCE`, and an `Exception` input returns `BACKEND_ERROR` without
inspecting or raising it. There is no retry, inference, callback or effect.

Only plain `bytes` are accepted. Before JSON allocation, input is bounded to
1,048,576 bytes, strict UTF-8, 67 objects, four object nesting levels, bounded
member counts and bounded encoded string lengths; arrays are refused. Decoding
then rejects duplicate fields (including escaped aliases), trailing non-whitespace
bytes, non-integer/nonfinite/negative/overflow numbers, malformed usage, unknown
or missing fields, more than 32 answers, and invalid Unicode/overlong labels.
Labels are nonempty scalar strings up to 1024 UTF-8 bytes, without normalization.
All answers must have existing host kinds/shapes and valid probability ranges
and sums. Only the selected question is validated against caller-owned levels:
its full exact label distribution must sum to 1,000,000 and its integer ordinal
must be within the original 2..255-level scale. Other questions are not claimed
to match their original requests. Original bytes, level ordering and caller
inputs are never rewritten; the decoded distribution is a new local dictionary.

The result has NO request ID or authenticated binding. The caller must retain
and correlate the original request and its ordered levels, and check freshness,
legality, current grants and any approval immediately before eventual effects.
Matching labels alone proves none of those things. Usage is validated as u64
metadata only; decoding neither charges spend nor grants authority. The result
is not permission to execute an action. This narrow bridge does not complete the
broader typed-decisions idea (#349).
