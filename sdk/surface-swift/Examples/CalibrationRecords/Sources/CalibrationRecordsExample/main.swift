import Foundation
import CogletSurface

// Caller-owned recorded answers only. No model, file or effect is invoked.
let menu = try LegalMenu(["keep", "drop"].enumerated().map {
    DecisionCandidate(label: $0.element, value: $0.offset)
})
let levels = try OrderedScore(["low", "high"].enumerated().map {
    ScoreLevel(label: $0.element, value: $0.offset)
})
let recordings = [
    CalibrationRecording(decisionID: "call-1/route", question: "face.route.v1", answer: .choice(
        menu: menu,
        answer: .success(DecisionChoiceAnswer(
            label: "drop", confidenceMillionths: 800_000,
            probabilities: [
                DecisionLabelProbability(label: "keep", millionths: 900_000),
                DecisionLabelProbability(label: "drop", millionths: 100_000)])))),
    CalibrationRecording(decisionID: "call-2/score", question: "face.route.v1", answer: .score(
        levels: levels,
        answer: .success(ScoreAnswer(
            ordinal: 0, probabilities: [
                ScoreProbabilityEntry(label: "low", millionths: 100_000),
                ScoreProbabilityEntry(label: "high", millionths: 900_000)],
            confidenceMillionths: 850_000)))),
]
let data = try CalibrationRecordsCollector().collect(recordings)
// Write only after the complete batch succeeds. Outcomes, freshness, legality,
// grants and effects remain the caller's separate responsibility.
FileHandle.standardOutput.write(data)
