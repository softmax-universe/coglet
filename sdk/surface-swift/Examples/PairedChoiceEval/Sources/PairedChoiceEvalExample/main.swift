import Foundation
import CogletSurface

// Explicitly recorded, caller-owned data only. No model or action is invoked.
func recording(_ labels: [String], caseID: String, choice: String) throws -> RecordedChoiceEvaluation<Int> {
    let menu = try LegalMenu(labels.enumerated().map {
        DecisionCandidate(label: $0.element, value: $0.offset)
    })
    let answer = DecisionChoiceAnswer(label: choice, confidenceMillionths: 0,
        probabilities: labels.map { DecisionLabelProbability(label: $0, millionths: 500_000) })
    return RecordedChoiceEvaluation(caseID: caseID, input: Data("original case input".utf8),
                                    menu: menu, correct: "a", answer: .success(answer))
}

let pairs = try ["route-1", "route-2"].map { caseID in
    try PairedChoiceEvaluation(
        forward: recording(["a", "b"], caseID: caseID, choice: "a"),
        reverse: recording(["b", "a"], caseID: caseID, choice: caseID == "route-1" ? "b" : "a"))
}
let data = try PairedChoiceEvalCollector().collect(pairs)
// Write only after the complete batch succeeds. Operational routing, freshness,
// legality, grants and effects are the caller's separate responsibility.
FileHandle.standardOutput.write(data)
