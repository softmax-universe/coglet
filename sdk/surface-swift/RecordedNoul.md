# Recorded Noul screening (opt-in, offline)

`RecordedNoul.decode(_:question:)` reads the existing host result bytes emitted
by `result_json` in `crates/coglet-llm/src/decide.rs` and returned by
`Journal.replay_bytes`. It returns the existing `DecisionAnswer.noul` value.
`RecordedNoul.screen(_:question:policy:)` composes this with the existing
`NoulScreen`: raw P(true), NOT certainty, compared inclusively against an
explicit threshold. A confident false skips at a high threshold.

No inference, callbacks, effects, retries, authority, or spend occur here. Usage
is validated as two unsigned 64-bit integers, not charged or interpreted.
The host result contains NO request ID. The caller must retain the original
request and owns correlation of bytes and question, freshness, current legality,
grants, and any downstream work. Selecting a name does not authenticate that
binding. This helper does not validate sibling answers against their questions.
It does not complete the broader typed-decisions idea (#349).

## Executable offline example

The following is also `RecordedNoulTests.testOfflineExample`, runnable from the
repository root with:

```sh
swift test --package-path sdk/surface-swift --filter RecordedNoulTests.testOfflineExample
```

```swift
import Foundation
import CogletSurface

let bytes = Data(#"{"answers":{"needs_reasoning":{"kind":"noul","noul":800000}},"usage":{"cost_microunits":3,"input_tokens":12}}"#.utf8)
let policy = try NoulScreen(thresholdMillionths: 800000)
let result = RecordedNoul.screen(.success(bytes), question: "needs_reasoning", policy: policy)
let recommendation: String
switch result {
case .proceed: recommendation = "proceed"
case .skip: recommendation = "skip"
case .fallback: recommendation = "fallback"
}
// recommendation == "proceed"; no expensive call or action was executed.
```

Applications should handle each case explicitly; `proceed` is only a screening
recommendation, never authorization. Pass `.failure(error)` for a failed backend:
it returns `.fallback(.backendError)`. A decode refusal returns
`.fallback(.malformedResult)`, even at threshold zero. For diagnostic refusals,
call `decode` directly and catch `RecordedNoulError`; it never returns a partial
selected answer. Invalid threshold configuration still throws in `NoulScreen`.
Original `Data`, names and policy inputs are never mutated or normalized.

## Bounded parsing and identity

Limits are fixed and public: 1 MiB input, 1024 JSON objects, 8192 JSON values,
16 levels of nesting (root depth zero), 255 answers and 1024 decoded UTF-8 bytes
per JSON string and requested question name. These are conservative local reader
limits, not changes to the host wire. Input byte and caller-label bounds precede
parsing; strict UTF-8 precedes the bounded structural walk. String source scans
are bounded before escape decoding. Oversized or excessively nested unselected
siblings refuse the entire record, not a partial selection.

Duplicate decoded keys anywhere (including escaped spellings), trailing bytes
other than JSON whitespace, malformed UTF-8/escapes, and non-unsigned-integer
numeric tokens refuse. The envelope is exactly `answers` and `usage`; usage is
exactly `input_tokens` and `cost_microunits`. The selected answer must be exactly
`{"kind":"noul","noul":N}` with integer `N` in 0...1_000_000. Missing names,
wrong kinds, unknown/missing selected fields, bool/string/null probabilities,
floats, exponent notation, negatives, nonfinite numbers and overflow refuse.

Keys and selection compare decoded UTF-8 bytes, NOT Swift String canonical
Unicode equality. `"é"` and `"e\u0301"` are distinct names; `"screen"` and
`"\u0073creen"` are the same name and cannot both occur. No NSNumber integer
coercion or String-keyed Foundation dictionary is used. All JSON strings are
bounded; unrelated choice/score fields are structurally checked but not converted
into decisions. Reuse the respective policy for other kinds, not this reader.

Full focused suite:

```sh
swift test --package-path sdk/surface-swift --filter RecordedNoulTests
```
