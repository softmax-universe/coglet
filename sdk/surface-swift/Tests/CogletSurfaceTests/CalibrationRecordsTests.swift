import Foundation
import XCTest
import CogletSurface

final class CalibrationRecordsTests: XCTestCase {
    private struct Failed: Error {}

    private var package: URL {
        URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent()
    }

    private var root: URL {
        package.deletingLastPathComponent().deletingLastPathComponent()
    }

    private func menu(_ labels: [String]) throws -> LegalMenu<Int> {
        try LegalMenu(labels.enumerated().map { DecisionCandidate(label: $0.element, value: $0.offset) })
    }

    private func levels(_ labels: [String]) throws -> OrderedScore<Int> {
        try OrderedScore(labels.enumerated().map { ScoreLevel(label: $0.element, value: $0.offset) })
    }

    private func choiceAnswer(_ labels: [String], choice: String, confidence: Int,
                              probabilities: [Int]? = nil) -> DecisionChoiceAnswer {
        let millionths = probabilities ?? labels.enumerated().map { $0.offset == 0 ? 1_000_000 : 0 }
        return DecisionChoiceAnswer(label: choice, confidenceMillionths: confidence,
            probabilities: zip(labels, millionths).map { DecisionLabelProbability(label: $0.0, millionths: $0.1) })
    }

    private func choice(_ id: String, question: String = "face.route.v1", labels: [String] = ["a", "b"],
                        pick: String = "a", confidence: Int = 800_000,
                        probabilities: [Int]? = nil,
                        answer: Result<DecisionChoiceAnswer, any Error>? = nil) throws -> CalibrationRecording<Int> {
        CalibrationRecording(decisionID: id, question: question, answer: .choice(
            menu: try menu(labels),
            answer: answer ?? .success(choiceAnswer(labels, choice: pick, confidence: confidence,
                                                    probabilities: probabilities))))
    }

    private func score(_ id: String, question: String = "face.route.v1", labels: [String] = ["low", "high"],
                       ordinal: Int = 0, confidence: Int = 850_000,
                       probabilities: [Int]? = nil,
                       answer: Result<ScoreAnswer, any Error>? = nil) throws -> CalibrationRecording<Int> {
        let millionths = probabilities ?? labels.enumerated().map { $0.offset == 0 ? 1_000_000 : 0 }
        let recorded = ScoreAnswer(ordinal: ordinal, probabilities: zip(labels, millionths).map {
            ScoreProbabilityEntry(label: $0.0, millionths: $0.1)
        }, confidenceMillionths: confidence)
        return CalibrationRecording(decisionID: id, question: question, answer: .score(
            levels: try levels(labels), answer: answer ?? .success(recorded)))
    }

    private func rows(_ data: Data) throws -> [[String: Any]] {
        try data.split(separator: 10, omittingEmptySubsequences: true).map {
            try XCTUnwrap(JSONSerialization.jsonObject(with: Data($0)) as? [String: Any])
        }
    }

    private func confidence(_ row: [String: Any]) -> Int {
        (row["confidence_millionths"] as? Int) ?? (row["confidence_millionths"] as? NSNumber)?.intValue ?? -1
    }

    func testValidChoiceAndScoreKeepReportedConfidence() throws {
        let nonArgmax = try choice("call-1/route", pick: "b", confidence: 800_000, probabilities: [900_000, 100_000])
        let lowTie = try choice("tie", pick: "b", confidence: 0, probabilities: [500_000, 500_000])
        let scoreNonArgmax = try score("call-2/score", ordinal: 0, confidence: 850_000,
                                       probabilities: [100_000, 900_000])
        XCTAssertEqual(try DecisionRouter(thresholdMillionths: 1).routeChoice(
            .success(choiceAnswer(["a", "b"], choice: "b", confidence: 0, probabilities: [500_000, 500_000])),
            menu: try menu(["a", "b"])), .escalate(.lowConfidence))
        let records = try rows(CalibrationRecordsCollector().collect([scoreNonArgmax, nonArgmax, lowTie]))
        XCTAssertEqual(records.map { $0["decision_id"] as? String }, ["call-1/route", "call-2/score", "tie"])
        XCTAssertEqual(records.map(confidence), [800_000, 850_000, 0])
        XCTAssertEqual(try ScoreRouter(thresholdMillionths: 900_000).route(
            .success(ScoreAnswer(ordinal: 0, probabilities: [
                ScoreProbabilityEntry(label: "low", millionths: 100_000),
                ScoreProbabilityEntry(label: "high", millionths: 900_000)], confidenceMillionths: 850_000)),
            levels: try levels(["low", "high"])), .fallback(.lowConfidence))
    }

    func testExactExistingCalibrationSchema() throws {
        let data = try CalibrationRecordsCollector().collect([
            try choice("call-1/route", confidence: 800_000),
            try score("call-2/score", confidence: 850_000)])
        let fixture = package.appendingPathComponent("Examples/CalibrationRecords/expected.jsonl")
        XCTAssertEqual(data, try Data(contentsOf: fixture))
        XCTAssertEqual(String(data: data, encoding: .utf8),
            "{\"decision_id\":\"call-1/route\",\"question\":\"face.route.v1\",\"confidence_millionths\":800000}\n" +
            "{\"decision_id\":\"call-2/score\",\"question\":\"face.route.v1\",\"confidence_millionths\":850000}\n")
        for row in try rows(data) {
            XCTAssertEqual(Set(row.keys), ["decision_id", "question", "confidence_millionths"])
            XCTAssertFalse(row["confidence_millionths"] is Bool)
            XCTAssertTrue(row["confidence_millionths"] is Int || row["confidence_millionths"] is NSNumber)
        }
        let numbers = try rows(data).map(confidence)
        XCTAssertEqual(numbers, [800_000, 850_000])
    }

    func testOutputConsumedByExistingReport() throws {
        let data = try CalibrationRecordsCollector().collect([
            try choice("call-1/route", confidence: 800_000),
            try score("call-2/score", confidence: 850_000)])
        XCTAssertEqual(data, try Data(contentsOf: package
            .appendingPathComponent("Examples/CalibrationRecords/expected.jsonl")))
        let bucket = try report(decisions: data, outcomes: Data(contentsOf: package
            .appendingPathComponent("Examples/CalibrationRecords/outcomes.jsonl")))
        XCTAssertEqual(bucket["sample_count"] as? Int, 2)
        XCTAssertEqual(bucket["labeled_count"] as? Int, 2)
        XCTAssertEqual(bucket["mean_confidence_millionths"] as? Int, 825_000)
        XCTAssertEqual(bucket["observed_accuracy_millionths"] as? Int, 500_000)
        XCTAssertEqual(bucket["calibration_error_millionths"] as? Int, 325_000)
    }

    func testMissingOutcomesRemainUnknown() throws {
        let data = try CalibrationRecordsCollector().collect([
            try choice("call-1/route", confidence: 800_000),
            try score("call-2/score", confidence: 850_000),
            try choice("call-3/route", confidence: 890_000)])
        let outcomes = Data("{\"decision_id\":\"call-1/route\",\"question\":\"face.route.v1\",\"correct\":true}\n{\"decision_id\":\"call-2/score\",\"question\":\"face.route.v1\",\"correct\":false}\n".utf8)
        let question = try report(decisions: data, outcomes: outcomes, wholeQuestion: true)
        XCTAssertEqual(question["sample_count"] as? Int, 3)
        XCTAssertEqual(question["labeled_count"] as? Int, 2)
        XCTAssertEqual(question["coverage_millionths"] as? Int, 666_667)
        XCTAssertEqual(question["observed_accuracy_millionths"] as? Int, 500_000)
        let bins = try XCTUnwrap(question["bins"] as? [[String: Any]])
        XCTAssertEqual(bins[8]["mean_confidence_millionths"] as? Int, 825_000)
        XCTAssertEqual(bins[8]["observed_accuracy_millionths"] as? Int, 500_000)
        XCTAssertEqual(bins[8]["calibration_error_millionths"] as? Int, 325_000)
        XCTAssertEqual(bins[8]["sample_count"] as? Int, 3)
        XCTAssertEqual(bins[8]["labeled_count"] as? Int, 2)
    }

    func testLateRefusalIsAtomic() throws {
        let good = try choice("call-1/route")
        let collector = try CalibrationRecordsCollector()
        XCTAssertEqual(try collector.collect([CalibrationRecording<Int>]()), Data())
        var answers: [Result<DecisionChoiceAnswer, any Error>] = [.failure(Failed())]
        let valid = [DecisionLabelProbability(label: "a", millionths: 1_000_000),
                     DecisionLabelProbability(label: "b", millionths: 0)]
        answers += [[], [valid[0]], [valid[0], valid[0]],
            [valid[0], DecisionLabelProbability(label: "missing", millionths: 0)],
            [DecisionLabelProbability(label: "a", millionths: 999_999), valid[1]]]
            .map { .success(DecisionChoiceAnswer(label: "a", confidenceMillionths: 0, probabilities: $0)) }
        answers.append(.success(DecisionChoiceAnswer(label: "missing", confidenceMillionths: 0, probabilities: valid)))
        for confidence in [-1, 1_000_001, Int.max] {
            answers.append(.success(DecisionChoiceAnswer(label: "a", confidenceMillionths: confidence, probabilities: valid)))
        }
        for answer in answers {
            XCTAssertThrowsError(try collector.collect([good, try choice("late", answer: answer)]))
        }
        XCTAssertThrowsError(try collector.collect([good, try score("late", answer: .failure(Failed()))]))
        XCTAssertThrowsError(try collector.collect([good, try score("late", ordinal: 9)]))
        XCTAssertThrowsError(try collector.collect([good, try choice("call-1/route", question: "other.v1")]))
        XCTAssertThrowsError(try collector.collect([good, try choice("", confidence: 1)]))
        XCTAssertThrowsError(try collector.collect([good, try choice(String(repeating: "x", count: 257))]))
        let maxID = String(repeating: "🦉", count: 256)
        _ = try collector.collect([try choice(maxID)])
        XCTAssertThrowsError(try collector.collect([good, try choice(maxID + "x")]))
    }

    func testReplayOrderAndEffectIsolation() throws {
        let a = try choice("call-1/route", labels: ["a", "b"], pick: "a", confidence: 800_000)
        let b = try score("call-2/score", labels: ["low", "high"], ordinal: 0, confidence: 850_000)
        let collector = try CalibrationRecordsCollector()
        let first = try collector.collect([b, a])
        XCTAssertEqual(try collector.collect([a, b]), first)
        XCTAssertEqual(try collector.collect([b, a]), first)
        if case .choice(let menu, _) = a.answer {
            XCTAssertEqual(menu.labels, ["a", "b"])
            XCTAssertEqual(menu.candidates.map(\.value), [0, 1])
        } else { return XCTFail("choice recording lost") }
        if case .score(let levels, _) = b.answer {
            XCTAssertEqual(levels.labels, ["low", "high"])
            XCTAssertEqual(levels.levels.map(\.value), [0, 1])
        } else { return XCTFail("score recording lost") }
        let nfc = "\u{e9}", nfd = "e\u{301}"
        let mixed = try collector.collect([try choice(nfd), try choice(nfc)])
        XCTAssertEqual(try collector.collect([try choice(nfc), try choice(nfd)]), mixed)
        let records = try rows(mixed)
        XCTAssertEqual(records.map { $0["decision_id"] as? String }.compactMap { $0 }.map { Array($0.utf8) }.sorted { $0.lexicographicallyPrecedes($1) },
                       [Array(nfc.utf8), Array(nfd.utf8)].sorted { $0.lexicographicallyPrecedes($1) })
        XCTAssertThrowsError(try CalibrationRecordsCollector(recordLimit: 1).collect([a, b]))
        XCTAssertEqual(try CalibrationRecordsCollector(byteLimit: first.count).collect([a, b]), first)
        XCTAssertThrowsError(try CalibrationRecordsCollector(byteLimit: first.count - 1).collect([a, b]))
        for limit in [0, -1, 8_193, Int.max] {
            XCTAssertThrowsError(try CalibrationRecordsCollector(recordLimit: limit))
        }
        for limit in [0, -1, CalibrationRecordsCollector.maximumBytes + 1] {
            XCTAssertThrowsError(try CalibrationRecordsCollector(byteLimit: limit))
        }
    }

    private func report(decisions: Data, outcomes: Data, wholeQuestion: Bool = false) throws -> [String: Any] {
        let scratch = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: scratch, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: scratch) }
        let decisionFile = scratch.appendingPathComponent("decisions.jsonl")
        let outcomeFile = scratch.appendingPathComponent("outcomes.jsonl")
        try decisions.write(to: decisionFile)
        try outcomes.write(to: outcomeFile)
        let process = Process()
        process.executableURL = URL(fileURLWithPath: "/usr/bin/env")
        process.currentDirectoryURL = root
        process.arguments = ["python3", "-B", "-m", "tools.offline", "decision", "calibration",
                             "--decisions", decisionFile.path, "--outcomes", outcomeFile.path]
        let stdout = Pipe(), stderr = Pipe()
        process.standardOutput = stdout
        process.standardError = stderr
        try process.run()
        let result = stdout.fileHandleForReading.readDataToEndOfFile()
        process.waitUntilExit()
        XCTAssertEqual(process.terminationStatus, 0, String(decoding: stderr.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self))
        XCTAssertEqual(try Data(contentsOf: decisionFile), decisions)
        let parsed = try XCTUnwrap(JSONSerialization.jsonObject(with: result) as? [String: Any])
        let questions = try XCTUnwrap(parsed["questions"] as? [[String: Any]])
        let question = try XCTUnwrap(questions.first)
        if wholeQuestion { return question }
        let bins = try XCTUnwrap(question["bins"] as? [[String: Any]])
        return try XCTUnwrap(bins[8])
    }
}
