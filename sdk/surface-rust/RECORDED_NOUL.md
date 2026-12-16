# Recorded Noul screening (opt-in, offline)

`recorded_noul::decode_noul` consumes the existing host
`crates/coglet-llm/src/decide.rs` result JSON returned by
`Journal::replay_bytes`: `answers` and `usage`, integer millionths, no request ID.
It adds no wire format, host change, inference, retry, spend, or effect execution.

Required invariant: the caller correlates bytes with the original request and
checks freshness, current legality, grants and safety before any effect. The
selected question name is not an authenticated request binding. Successful decode
is not evidence of calibrated accuracy, and Proceed is not authorization.
Backend failures do not have successful host result bytes; pass
`Err(AnswerError::Backend)` rather than inventing a JSON error envelope.

## Executable public example

Run `cargo test --locked -p coglet-surface-rust --doc recorded_noul` from the
repository root. This exact example is included in the module documentation.
The compact fixture has the same fields and sorted object keys as the current
host serializer. Existing recordings remain borrowed and unchanged.

```rust
use coglet_surface_rust::decision::{AnswerError, Probability};
use coglet_surface_rust::noul_screen::Screen;
use coglet_surface_rust::recorded_noul::{decode_noul, screen_recorded_noul};

let bytes = br#"{"answers":{"worth_calling":{"kind":"noul","noul":800000}},"usage":{"cost_microunits":0,"input_tokens":12}}"#;
let threshold = Probability::new(800_000).unwrap();
let selected = decode_noul(Ok(bytes), "worth_calling").unwrap();
assert_eq!(selected.p_true(), 800_000); // Original integer, never certainty.
assert!(std::ptr::eq(selected.original_bytes().as_ptr(), bytes.as_ptr()));
assert_eq!(selected.screen(threshold), Screen::Proceed { p_true: 800_000 });
assert_eq!(screen_recorded_noul(Ok(bytes), "absent", threshold),
           Screen::Fallback(AnswerError::Malformed));
assert_eq!(screen_recorded_noul(Err(AnswerError::Backend), "worth_calling", threshold),
           Screen::Fallback(AnswerError::Backend));
// A recommendation only: no downstream call or effect is made here.
```

`screen_recorded_noul` composes decoding with the existing `noul_screen` helper.
It compares raw P(true), NOT max(P(true), P(false)). Equality proceeds; lower
values skip. A 500000 tie proceeds at threshold 500000; zero proceeds at threshold
zero. Confident false skips at high thresholds. Decode failures produce explicit
Fallback and never a partial selected result.

## Local refusal bounds

The decoder checks the 1 MiB host byte ceiling before UTF-8/JSON work, then
preflights strings (at most 6144 encoded bytes), 67 objects and depth four; arrays
are not part of this host result shape. These are local decoder implementation
bounds, not a new schema. Object keys are checked for decoded UTF-8 byte length,
uniqueness and count before their values are decoded: 1..32 answers, 1..256-byte
question names, 2..255-entry distributions and 1..1024-byte option labels.
Other Choice/Score answers are structurally validated to allow mixed host results;
the caller still owns their original-request validation.

All result/usage/answer fields are required and closed; duplicates (including
escaped-equivalent keys), extra JSON/trailing non-whitespace bytes, invalid UTF-8,
wrong kinds, missing names, floats/bools/negative integers, nonfinite or
out-of-domain probabilities are refused. Whitespace and object ordering need not
be canonical; original bytes are retained, not reserialized. Usage accepts only
host `u64` values. Validation of the entire supplied result completes before the
selected integer is exposed. Errors contain no backend strings or record data.

Acceptance: `cargo test --locked -p coglet-surface-rust --test recorded_noul`.
This implements only the recorded Noul screen slice of idea #349, not its broader
capability, live backend, calibration or product acceptance.
