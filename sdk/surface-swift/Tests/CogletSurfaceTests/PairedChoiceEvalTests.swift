import Foundation
import XCTest
import CogletSurface

final class PairedChoiceEvalTests: XCTestCase {
    private struct Failed: Error {}

    private func menu(_ labels: [String]) throws -> LegalMenu<Int> {
        try LegalMenu(labels.enumerated().map { DecisionCandidate(label: $0.element, value: $0.offset) })
    }

    private func answer(_ labels: [String], choice: String? = nil,
                        confidence: Int = 0) -> Result<DecisionChoiceAnswer, any Error> {
        .success(DecisionChoiceAnswer(label: choice ?? labels[0], confidenceMillionths: confidence,
            probabilities: labels.enumerated().map {
                DecisionLabelProbability(label: $0.element, millionths: $0.offset == 0 ? 1_000_000 : 0)
            }))
    }

    private func recording(_ labels: [String], caseID: String = "case", input: Data = Data([1, 2, 3]),
                           correct: String = "a", choice: String? = nil,
                           result: Result<DecisionChoiceAnswer, any Error>? = nil) throws -> RecordedChoiceEvaluation<Int> {
        RecordedChoiceEvaluation(caseID: caseID, input: input, menu: try menu(labels), correct: correct,
                                 answer: result ?? answer(labels, choice: choice))
    }

    private func pair(_ labels: [String] = ["a", "b"], caseID: String = "case",
                      correct: String = "a", forward: String = "a", reverse: String = "b") throws -> PairedChoiceEvaluation<Int> {
        try PairedChoiceEvaluation(
            forward: recording(labels, caseID: caseID, correct: correct, choice: forward),
            reverse: recording(labels.reversed(), caseID: caseID, correct: correct, choice: reverse))
    }

    private func rows(_ data: Data) throws -> [[String: Any]] {
        try data.split(separator: 10).map {
            try XCTUnwrap(JSONSerialization.jsonObject(with: Data($0)) as? [String: Any])
        }
    }

    func testReversalStableChosenIDsReplayAndUnchangedInputs() throws {
        let p = try pair(["a", "b", "c"], forward: "c", reverse: "a")
        let collector = try PairedChoiceEvalCollector()
        let before = p.forward.input
        let output = try collector.collect([p])
        XCTAssertEqual(try collector.collect([p]), output)
        let records = try rows(output)
        XCTAssertEqual(records[0]["candidates"] as? [String], ["a", "b", "c"])
        XCTAssertEqual(records[1]["candidates"] as? [String], ["c", "b", "a"])
        XCTAssertEqual(records[0]["choice"] as? String, "c")
        XCTAssertEqual(records[1]["choice"] as? String, "a")
        XCTAssertEqual(p.forward.input, before)
        XCTAssertEqual(p.forward.menu.labels, ["a", "b", "c"])
        XCTAssertEqual(p.forward.menu.candidates.map(\.value), [0, 1, 2])
    }

    func testUnicodeLabelsHaveExactIdentityAndScalarBounds() throws {
        let a = "\u{e9}", b = "e\u{301}"
        let data = try PairedChoiceEvalCollector().collect([pair([a, b], caseID: "猫🦉", correct: a, forward: a, reverse: b)])
        let records = try rows(data)
        XCTAssertEqual(Array(try XCTUnwrap(records[0]["choice"] as? String).utf8), Array(a.utf8))
        XCTAssertEqual(Array(try XCTUnwrap(records[1]["choice"] as? String).utf8), Array(b.utf8))
        let maxLabel = String(repeating: "🦉", count: 128)
        _ = try PairedChoiceEvalCollector().collect([pair([maxLabel, "b"], correct: maxLabel, forward: maxLabel)])
        for invalid in [String(repeating: "x", count: 129), " \t\n", "\u{1c}", "\u{85}"] {
            XCTAssertThrowsError(try PairedChoiceEvalCollector().collect([pair([invalid, "b"], correct: invalid, forward: invalid)]))
        }
        // Canonically equivalent case IDs are distinct, as in Python's evaluator.
        _ = try PairedChoiceEvalCollector().collect([pair(caseID: a), pair(caseID: b)])
        let mismatched = try PairedChoiceEvaluation(
            forward: recording([a, b], correct: a), reverse: recording([b, a], correct: b))
        XCTAssertThrowsError(try PairedChoiceEvalCollector().collect([mismatched]))
    }

    func testTwoAnd255CandidateBoundaries() throws {
        for count in [2, 255] {
            let labels = (0..<count).map { "id-\($0)" }
            let data = try PairedChoiceEvalCollector().collect([
                pair(labels, correct: labels[0], forward: labels[0], reverse: labels[count - 1])])
            XCTAssertEqual(try rows(data).count, 2)
        }
        for count in [0, 1, 256] {
            XCTAssertThrowsError(try menu((0..<count).map { "id-\($0)" }))
        }
        XCTAssertThrowsError(try menu(["a", "a"]))
    }

    func testTieAndLowConfidenceAreRecordedWithoutNewSelection() throws {
        let tie = DecisionChoiceAnswer(label: "b", confidenceMillionths: 0, probabilities: [
            DecisionLabelProbability(label: "a", millionths: 500_000),
            DecisionLabelProbability(label: "b", millionths: 500_000)])
        let p = try PairedChoiceEvaluation(
            forward: recording(["a", "b"], result: .success(tie)),
            reverse: recording(["b", "a"], result: .success(tie)))
        XCTAssertEqual(try DecisionRouter(thresholdMillionths: 1).routeChoice(.success(tie), menu: menu(["a", "b"])),
                       .escalate(.lowConfidence))
        let records = try rows(PairedChoiceEvalCollector().collect([p]))
        XCTAssertEqual(records.map { $0["choice"] as? String }, ["b", "b"])
    }

    func testRefusesMismatchedCasesInputsTruthAndMenus() throws {
        let f = try recording(["a", "b", "c"])
        let bad = try [
            recording(["c", "b", "a"], caseID: "other"),
            recording(["c", "b", "a"], input: Data([9])),
            recording(["c", "b", "a"], correct: "b"),
            recording(["a", "b", "c"]),
            recording(["b", "c", "a"]),
            recording(["d", "b", "a"])
        ]
        for r in bad {
            XCTAssertThrowsError(try PairedChoiceEvalCollector().collect([.init(forward: f, reverse: r)]))
        }
        XCTAssertThrowsError(try PairedChoiceEvalCollector().collect([pair(correct: "missing")]))
        XCTAssertThrowsError(try PairedChoiceEvalCollector().collect([pair(caseID: " ")]))
    }

    func testRefusesMalformedAndFailedAnswersAtomically() throws {
        let valid = [DecisionLabelProbability(label: "a", millionths: 1_000_000),
                     DecisionLabelProbability(label: "b", millionths: 0)]
        let distributions = [[], [valid[0]], [valid[0], valid[0]],
            [valid[0], DecisionLabelProbability(label: "missing", millionths: 0)],
            [valid[0], DecisionLabelProbability(label: "b", millionths: -1)],
            [DecisionLabelProbability(label: "a", millionths: Int.max), valid[1]],
            [DecisionLabelProbability(label: "a", millionths: 999_999), valid[1]]]
        var results: [Result<DecisionChoiceAnswer, any Error>] = [.failure(Failed())]
        results += distributions.map { .success(.init(label: "a", confidenceMillionths: 0, probabilities: $0)) }
        for confidence in [-1, 1_000_001, Int.max, Int.min] {
            results.append(.success(.init(label: "a", confidenceMillionths: confidence, probabilities: valid)))
        }
        results.append(.success(.init(label: "missing", confidenceMillionths: 0, probabilities: valid)))
        for result in results {
            for reverseBad in [false, true] {
                let p = try PairedChoiceEvaluation(
                    forward: recording(["a", "b"], result: reverseBad ? nil : result),
                    reverse: recording(["b", "a"], result: reverseBad ? result : nil))
                // A preceding good pair must not escape on a later failure.
                XCTAssertThrowsError(try PairedChoiceEvalCollector().collect([pair(caseID: "good"), p]))
                XCTAssertEqual(p.forward.input, Data([1, 2, 3]))
            }
        }
    }

    func testBatchAndExactByteBounds() throws {
        let p = try pair()
        let collector = try PairedChoiceEvalCollector(pairLimit: 1)
        let output = try collector.collect([p])
        XCTAssertThrowsError(try collector.collect([PairedChoiceEvaluation<Int>]()))
        XCTAssertThrowsError(try collector.collect([p, pair(caseID: "two")]))
        XCTAssertThrowsError(try PairedChoiceEvalCollector().collect([p, p]))
        XCTAssertThrowsError(try PairedChoiceEvalCollector().collect(Array(repeating: p, count: 5_001)))
        for limit in [0, -1, 5_001, Int.max] {
            XCTAssertThrowsError(try PairedChoiceEvalCollector(pairLimit: limit))
        }
        for limit in [0, -1, PairedChoiceEvalCollector.maximumBytes + 1, Int.max] {
            XCTAssertThrowsError(try PairedChoiceEvalCollector(byteLimit: limit))
        }
        XCTAssertEqual(try PairedChoiceEvalCollector(byteLimit: output.count).collect([p]), output)
        XCTAssertThrowsError(try PairedChoiceEvalCollector(byteLimit: output.count - 1).collect([p]))
    }

    func testActualOfflineReportWorsePickAggregateAndFixture() throws {
        let data = try PairedChoiceEvalCollector().collect([
            pair(caseID: "route-1"), pair(caseID: "route-2", reverse: "a")])
        // Resolve from source, not current directory; no network/provider is involved.
        let package = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent()
        let root = package.deletingLastPathComponent().deletingLastPathComponent()
        let fixture = package.appendingPathComponent("Examples/PairedChoiceEval/expected.jsonl")
        XCTAssertEqual(data, try Data(contentsOf: fixture))
        let scratch = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: scratch, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: scratch) }
        let input = scratch.appendingPathComponent("paired.jsonl")
        try data.write(to: input)
        let process = Process()
        process.executableURL = URL(fileURLWithPath: "/usr/bin/env")
        process.currentDirectoryURL = root
        process.arguments = ["python3", "-B", "-m", "tools.offline", "decision", "eval", input.path]
        let stdout = Pipe(), stderr = Pipe()
        process.standardOutput = stdout
        process.standardError = stderr
        try process.run()
        let result = stdout.fileHandleForReading.readDataToEndOfFile()
        process.waitUntilExit()
        XCTAssertEqual(process.terminationStatus, 0, String(decoding: stderr.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self))
        let report = try XCTUnwrap(JSONSerialization.jsonObject(with: result) as? [String: Any])
        let summary = try XCTUnwrap(report["summary"] as? [String: Any])
        XCTAssertEqual(summary["records"] as? Int, 4)
        XCTAssertEqual(summary["complete_pairs"] as? Int, 2)
        XCTAssertEqual(summary["worse_correct_cases"] as? Int, 1)
        XCTAssertEqual(summary["worse_accuracy"] as? Double, 0.5)
        XCTAssertEqual(summary["disagreements"] as? Int, 1)
        XCTAssertEqual(try Data(contentsOf: input), data)
        XCTAssertEqual(try Data(contentsOf: fixture), data)
    }
}
