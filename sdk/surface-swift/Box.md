# Local Box validation and confidence routing

`CogletSurface` (Swift tools 6.0; macOS 14 / iOS 17) exports `BoxContext`,
`BoxAnswer`, and `BoxRouter` without another import or provider dependency.
This opt-in utility consumes caller-owned recorded values. It does not call a
model, decode a wire answer, register `decide.ask`, perform effects, or change
SDK defaults. Generated types and frozen protocols are unchanged.

## Supported coordinates

Pass `.topLeftHalfOpenIntegerPixels` explicitly. The image origin is the top-left;
x increases right and y increases down. Edges describe
`[left, right) × [top, bottom)`. Each dimension must be in `1...1_000_000`.
Edges must satisfy `0 <= left < right <= width` and
`0 <= top < bottom <= height`. A full image is `(0, 0, width, height)`;
its final pixel is `(width-1, height-1, width, height)`.

Only exact integer pixel edges are supported. Normalized units, percentages,
inclusive edges, center/size, rotation, scaling and orientation conversion are
not supported or guessed. Do not relabel those coordinates as pixels: the helper
cannot detect a dishonest/mistaken units declaration. The caller must establish
the recorded answer's convention, image identity and dimensions before routing.
No edge is rounded or silently clamped. Extreme integers are refused before
subtraction; validated area uses UInt64 (maximum 10^12 square pixels).

Confidence and thresholds reuse `DecisionProbability`: exact integer millionths
in `0...1_000_000`. These typed fields cannot represent NaN or infinity. At the
caller-owned decoding boundary reject noninteger, nonfinite, out-of-range or
wrong-kind input, rather than coercing it to Int. Use a failure or missing answer
when decoding fails. There is no floating-point conversion API.

## Usage

```swift
import CogletSurface

let image = try BoxContext(width: 640, height: 480,
                           coordinates: .topLeftHalfOpenIntegerPixels,
                           requestID: "recorded-frame-42", questionID: "target")
let recorded = BoxAnswer(edges: BoxEdges(left: 10, top: 20, right: 80, bottom: 90),
                         confidenceMillionths: 850_000,
                         requestID: "recorded-frame-42", questionID: "target")
let router = try BoxRouter(thresholdMillionths: 850_000)
switch router.route(.success(recorded), context: image) {
case .selected(let rectangle):
    // Pure value: rectangle.edges, width, height, areaPixels, context, confidence.
    // Caller must still check freshness, legality, privacy and effect authority.
    print(rectangle.edges)
case .refuse(let reason):
    // Caller chooses a safe baseline; nothing is executed here.
    print(reason)
case .escalate(let reason):
    // Caller decides whether/how to ask a slower path. No automatic provider call.
    print(reason)
}
```

Invalid configuration throws; invalid/missing answer data refuses. Only an
otherwise valid answer with confidence strictly below the threshold escalates;
equality selects, including confidence/threshold zero and one million. Malformed
geometry/bindings take precedence over low confidence. `.success(nil)` refuses
as missing, and `.failure(error)` refuses as backend error without inspecting or
retrying it. Missing edges or confidence refuse as malformed.

Optional expected request/question IDs are checked independently, byte-for-byte
UTF-8, including missing-answer-ID refusal. Any supplied ID must be nonempty and
at most 1024 UTF-8 bytes. An answer ID without an expected ID is merely metadata,
not verified identity. Bindings are not authentication, freshness or grants.

Inputs and results are immutable values; repeated evaluation is deterministic.
Selection validates local geometry and reported confidence only, not model
grounding accuracy, confidence calibration, provider support or effect authority.

## Tests

```sh
swift test --package-path sdk/surface-swift --filter BoxTests
```

The public-import usage test, boundary tables and exhaustive small-image property
test cover dimensions, nonempty ordered/in-image edges, extreme integers, area,
confidence/threshold bounds and equality, missing/error data, optional exact-byte
bindings, unchanged inputs and repeated evaluation.
