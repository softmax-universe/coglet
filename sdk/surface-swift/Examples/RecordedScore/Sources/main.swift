import Foundation
import CogletSurface

// Synthetic local fixture only; no journal discovery, network, provider or effect.
let recorded = Data(#"{"answers":{"attention":{"kind":"score","score":1,"probabilities":{"keep":1000000,"review":0},"confidence":800000}},"usage":{"input_tokens":0,"cost_microunits":0}}"#.utf8)
let levels = try OrderedScore([
    ScoreLevel(label: "keep", value: "keep current presence"),
    ScoreLevel(label: "review", value: "offer caller-owned review")
])
let router = try ScoreRouter(thresholdMillionths: 800_000)
// The host result has no request ID. A real caller must correlate these bytes to
// its own request and recheck freshness/legality/grants before any later effect.
switch router.routeRecorded(.success(recorded), question: "attention", levels: levels) {
case .selected(let score):
    print("ordinal=\(score.ordinal) value=\(score.level.value) confidence=\(score.confidence.millionths)")
case .fallback(let reason):
    print("refused: \(reason)")
}
