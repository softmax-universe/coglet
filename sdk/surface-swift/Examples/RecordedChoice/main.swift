import Foundation
import CogletSurface

// Offline fixture in the existing coglet-llm decide::result_json format.
// This is test data, not a provider response, journal-authenticity proof or grant.
let recorded = Data(#"{"answers":{"move":{"choice":"hold","confidence":800000,"kind":"choice","probabilities":{"advance":200000,"hold":800000}}},"usage":{"cost_microunits":0,"input_tokens":7}}"#.utf8)
struct Move { let destination: String }
let menu = try LegalMenu([
    DecisionCandidate(label: "advance", value: Move(destination: "north")),
    DecisionCandidate(label: "hold", value: Move(destination: "current")),
])
let router = try DecisionRouter(thresholdMillionths: 800_000)
switch router.routeRecordedChoice(.success(recorded), question: "move", menu: menu) {
case .act(let candidate):
    // Selection only. A real caller must recheck freshness, legality and grants
    // before executing this same caller-owned value through its ordinary path.
    print("selected \(candidate.label): \(candidate.value.destination); no effect executed")
case .escalate(let reason): print("escalate: \(reason); no candidate selected")
case .fallback(let reason): print("fallback: \(reason); no candidate selected")
}
