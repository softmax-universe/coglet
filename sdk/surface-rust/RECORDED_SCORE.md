# Recorded host Score, offline

`recorded_score` is opt-in: pass existing `Journal::replay_bytes` result bytes
from `crates/coglet-llm/src/decide.rs` without re-encoding. No new schema, host
change, backend call, retry, weighted-score behavior, effect or spend is involved.
The host emits integer millionths and a zero-based Score ordinal, not a label or
floating-point expected value. The ordinal is never inferred from argmax.

The host result has NO request ID. The caller MUST correlate these bytes and the
selected question with the original request and its original ordered levels.
This decoder cannot authenticate that association, detect a stale recording,
check current legality, or grant authority. Even Ready needs the caller's normal
freshness, legality and grant checks before any effect. Retain original bytes and
request inputs for replay; this API only borrows them and never normalizes them.

## Executable public API example

This program runs without a provider, host or credentials. This file is included
in the public module documentation, so `cargo test --locked -p
coglet-surface-rust --doc recorded_score` compiles and executes this exact block.
The integration test `public_documented_offline_example` exercises the same path:

```rust
use coglet_surface_rust::decision::{AnswerError, Escalation, Probability, Route};
use coglet_surface_rust::recorded_score::{route_recorded_score, RecordedScoreError};
use coglet_surface_rust::score::Score;

fn main() {
    // These labels/order belong to the ORIGINAL caller request, not the JSON map.
    let levels = ["low", "high"];
    let policy = Score::new(&levels).unwrap();
    // Literal existing host result_json encoding, as returned by replay_bytes.
    let recorded = br#"{"answers":{"risk":{"confidence":800000,"kind":"score","probabilities":{"high":500000,"low":500000},"score":1}},"usage":{"cost_microunits":0,"input_tokens":7}}"#;
    let threshold = Probability::new(800_000).unwrap();
    match route_recorded_score(Ok(recorded), "risk", &policy, threshold) {
        Ok(Route::Ready(selected)) => {
            assert_eq!((selected.label, selected.ordinal), ("high", 1));
            // Selection only. No action is executed here.
        }
        Ok(Route::Escalate(Escalation::LowConfidence)) => {
            // Caller retains its existing fallback; no inference is invoked here.
        }
        Err(RecordedScoreError::MissingQuestion) => panic!("wrong recording/question"),
        Err(RecordedScoreError::Backend) => panic!("caller reported backend failure"),
        Err(RecordedScoreError::Malformed) => panic!("invalid record"),
        Ok(Route::Escalate(other)) => panic!("policy refused: {other:?}"),
    }
    assert_eq!(
        route_recorded_score(Err(AnswerError::Backend), "risk", &policy, threshold),
        Err(RecordedScoreError::Backend),
    );
}
```

Run `cargo test --locked -p coglet-surface-rust --test recorded_score`.

## Refusal and bounds

`decode_recorded_score` returns a validated projection, or a refusal with no
partial selected answer. `route_recorded_score` composes decoding with the
existing `Score::select` validation and confidence routing. `RecordedScore::select`
revalidates against the supplied Score each time; never supply a different
request's ordering. Missing question and backend failure are explicit errors,
not low confidence. Backend errors are supplied via `Err(AnswerError::Backend)`;
they are not invented as an on-wire error envelope. Error strings are not retained.

The decoder bounds the full input to 1 MiB before UTF-8/JSON work, JSON depth to
8, nodes to 32,768 and each object to 255 entries. Strings/keys are limited to
1,024 decoded UTF-8 bytes before storing/cloning; serde's escaped-string scratch
work is bounded by the initial byte ceiling. Answer count is 1..=32 and question
names 1..=256 bytes. Caller levels use the existing Score constructor's 2..=255
unique labels of 1..=1,024 bytes. Labels use exact equality, no normalization.

Duplicate decoded JSON keys at every depth, trailing non-whitespace, arrays,
null, booleans, negative/float integer substitutions, nonfinite/overflow numbers,
unknown/missing envelope/usage/selected fields, wrong selected kind, missing or
extra labels, out-of-range mass/confidence/ordinal and incorrect mass sums refuse.
Other answers are only structurally bounded and duplicate-checked: selecting
one question does not validate other answers against their original requests.
Usage requires the host's two unsigned integer fields but grants no spend rights.
The full distribution must cover the original labels exactly once, including
zero masses, and sum exactly to 1,000,000. Confidence is independent of score and
mass; ties are permitted. Threshold equality is Ready, as in existing Score.
Reported confidence is not a calibration guarantee. This slice does not close
broader idea #349 or claim a live inference integration.
