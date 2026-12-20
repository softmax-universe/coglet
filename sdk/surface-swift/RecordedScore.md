# Recorded host Score results

`ScoreRouter.routeRecorded(_:question:levels:)` composes the actual host
`decide.ask` replay-result JSON with the existing ordered Score policy. It is
an offline value operation, not a Session method, provider client or transport.
The broader [typed-decisions idea](../../docs/ideas/typed-decisions-system-one.md)
remains open. Choice and Noul are outside this helper.

Run the executable synthetic fixture (no external dependencies or provider calls):

```sh
swift run --package-path sdk/surface-swift/Examples/RecordedScore RecordedScoreExample
swift test --package-path sdk/surface-swift --filter RecordedScoreTests
```

The example prints `ordinal=1 value=offer caller-owned review confidence=800000`.
The selected ordinal is intentionally not the distribution's argmax. Confidence
is independently reported, not derived from the selected probability; equality
meets the caller's threshold.

## Public integration

```swift
import Foundation
import CogletSurface

let levels = try OrderedScore([
    ScoreLevel(label: "keep", value: "keep current presence"),
    ScoreLevel(label: "review", value: "offer caller-owned review")
])
let router = try ScoreRouter(thresholdMillionths: 800_000)
let bytes = Data(#"{"answers":{"attention":{"kind":"score","score":1,"probabilities":{"keep":1000000,"review":0},"confidence":800000}},"usage":{"input_tokens":0,"cost_microunits":0}}"#.utf8)
let outcome = router.routeRecorded(.success(bytes), question: "attention", levels: levels)
// Handle .selected or explicit .fallback(.malformedResult/.lowConfidence).
// Supply .failure(error) for an upstream failure -> .fallback(.backendError).
```

Host fields are `answers` and `usage` (`input_tokens`, `cost_microunits` unsigned
64-bit integers). Select one byte-exact question name. Its answer must contain
exactly `kind`, `score`, `probabilities`, `confidence`, with kind `score`, a
zero-based ordinal into the caller's original 2...255 levels, integer millionths
in 0...1_000_000 and a complete byte-exact label distribution totaling 1_000_000.
Distribution order is irrelevant; output probabilities follow caller level
order. Values (including object identity) and input bytes are preserved.
Malformed input takes precedence over low confidence; refusal carries no partial
selection. No callbacks, fallback actions, retries or effects are executed.

The dedicated reader rejects duplicate JSON keys at every object level,
including escape-equivalent keys, while retaining canonically equivalent but
UTF-8-distinct labels. It rejects bool/float/exponent-as-integer, negative and
nonfinite numbers, integer overflow, invalid UTF-8/escapes, trailing input,
unknown/missing selected-answer fields, wrong kinds and missing questions.
Nonselected answers are syntax/budget checked but not semantically interpreted.
It does not claim to validate those questions or the original host request.

## Bounds and authority

Before copying input or decoding strings: at most 1,048,576 bytes. During parsing:
four object levels, 67 objects total, 20,000 values, 255 members per object,
1024 decoded UTF-8 bytes per string (with a 6144-byte encoded-content ceiling).
The result allows 1...32 answers. These bounds accommodate the host's 32-question,
255-label result shape. Oversized or more general JSON is refused, not truncated.

The host result has **no request ID**. The caller must supply only explicitly
owned local fixture/recording bytes and bind them to its original named request,
level order and policy. This helper cannot establish authenticity, correlation,
freshness, calibrated confidence, consent, legality or grants. Usage is checked
for shape, not charged. Selection grants no authority: recheck all obligations at
the actual effect boundary. Never discover private production journals or infer
consent from a valid result. No ABI, wire contract or privacy boundary changes.
