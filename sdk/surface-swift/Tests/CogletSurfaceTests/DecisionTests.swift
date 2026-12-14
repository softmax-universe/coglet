import Foundation
import XCTest
@testable import CogletSurface

final class DecisionTests: XCTestCase {
    private struct Boom: Error {}

    /// Candidates whose value is a closure: selection must never invoke it.
    private final class Effects: @unchecked Sendable { var calls = 0 }

    private func menu(_ count: Int) throws -> LegalMenu<Int> {
        try LegalMenu((0..<count).map { DecisionCandidate(label: "move-\($0)", value: $0) })
    }
    private func router(_ threshold: Int) throws -> DecisionRouter { try DecisionRouter(thresholdMillionths: threshold) }

    // MARK: menu

    func testMenuSizes1_2_255_256() throws {
        XCTAssertThrowsError(try menu(0)) { XCTAssertEqual($0 as? DecisionError, .invalidMenuSize(0)) }
        XCTAssertThrowsError(try menu(1)) { XCTAssertEqual($0 as? DecisionError, .invalidMenuSize(1)) }
        XCTAssertEqual(try menu(2).labels, ["move-0", "move-1"])
        XCTAssertEqual(try menu(255).candidates.count, 255)
        XCTAssertThrowsError(try menu(256)) { XCTAssertEqual($0 as? DecisionError, .invalidMenuSize(256)) }
    }

    func testEmptyAndOversizedLabelsRejected() {
        XCTAssertThrowsError(try LegalMenu([DecisionCandidate(label: "", value: 0), DecisionCandidate(label: "a", value: 1)])) {
            XCTAssertEqual($0 as? DecisionError, .invalidLabel)
        }
        let longest = String(repeating: "x", count: 1024)
        XCTAssertNoThrow(try LegalMenu([DecisionCandidate(label: longest, value: 0), DecisionCandidate(label: "a", value: 1)]))
        XCTAssertThrowsError(try LegalMenu([DecisionCandidate(label: longest + "x", value: 0), DecisionCandidate(label: "a", value: 1)])) {
            XCTAssertEqual($0 as? DecisionError, .invalidLabel)
        }
    }

    func testDuplicateLabelsRejected() {
        XCTAssertThrowsError(try LegalMenu([DecisionCandidate(label: "a", value: 0), DecisionCandidate(label: "b", value: 1),
                                            DecisionCandidate(label: "a", value: 2)])) {
            XCTAssertEqual($0 as? DecisionError, .duplicateLabel("a"))
        }
    }

    func testLabelsAreByteExactNotUnicodeNormalized() throws {
        // "é" precomposed vs decomposed are distinct labels on the wire (byte-wise comparison).
        let m = try LegalMenu([DecisionCandidate(label: "\u{e9}", value: 0), DecisionCandidate(label: "e\u{301}", value: 1)])
        XCTAssertEqual(m.candidate(forLabel: "\u{e9}")?.value, 0)
        XCTAssertEqual(m.candidate(forLabel: "e\u{301}")?.value, 1)
    }

    // MARK: choice routing

    func testValidChoiceReturnsExactCallerOwnedCandidate() throws {
        let m = try menu(3)
        let route = try router(800_000).route(.success(.choice(label: "move-2", confidenceMillionths: 900_000)), menu: m)
        guard case .act(let picked) = route else { return XCTFail("expected act, got \(route)") }
        XCTAssertEqual(picked, m.candidates[2])
        XCTAssertEqual(picked.value, 2)
    }

    func testSelectionNeverInvokesCandidateCallbacks() throws {
        let effects = Effects()
        let m = try LegalMenu([
            DecisionCandidate<() -> Void>(label: "a", value: { effects.calls += 1 }),
            DecisionCandidate<() -> Void>(label: "b", value: { effects.calls += 1 }),
        ])
        let r = try router(0)
        _ = r.route(.success(.choice(label: "a", confidenceMillionths: 1_000_000)), menu: m)
        _ = r.route(.success(.choice(label: "zzz", confidenceMillionths: 1_000_000)), menu: m)
        _ = r.route(.failure(Boom()), menu: m)
        XCTAssertEqual(effects.calls, 0)
        // Only the caller executing the returned candidate has an effect.
        guard case .act(let picked) = r.route(.success(.choice(label: "b", confidenceMillionths: 5)), menu: m) else {
            return XCTFail("expected act")
        }
        XCTAssertEqual(effects.calls, 0)
        picked.value()
        XCTAssertEqual(effects.calls, 1)
    }

    func testUnofferedChoiceFallsBackNeverActs() throws {
        let m = try menu(3)
        for label in ["move-3", "", "MOVE-0", "move-0 ", "move-0\u{0}"] {
            let route = try router(0).route(.success(.choice(label: label, confidenceMillionths: 1_000_000)), menu: m)
            XCTAssertEqual(route, .fallback(.unofferedChoice), label)
        }
    }

    func testBackendErrorFallsBack() throws {
        XCTAssertEqual(try router(0).route(.failure(Boom()), menu: try menu(2)), .fallback(.backendError))
        XCTAssertEqual(try router(0).routeNoul(.failure(Boom())), .fallback(.backendError))
    }

    func testMalformedResultFallsBack() throws {
        let m = try menu(2)
        let r = try router(0)
        XCTAssertEqual(r.route(.success(.choice(label: "move-0", confidenceMillionths: -1)), menu: m), .fallback(.malformedResult))
        XCTAssertEqual(r.route(.success(.choice(label: "move-0", confidenceMillionths: 1_000_001)), menu: m), .fallback(.malformedResult))
        XCTAssertEqual(r.route(.success(.choice(label: "move-0", confidenceMillionths: Int.max)), menu: m), .fallback(.malformedResult))
        // Malformed outranks unoffered: a bad number is never trusted alongside any label.
        XCTAssertEqual(r.route(.success(.choice(label: "nope", confidenceMillionths: -1)), menu: m), .fallback(.malformedResult))
        // Wrong answer kind for the question asked.
        XCTAssertEqual(r.route(.success(.noul(trueMillionths: 1_000_000)), menu: m), .fallback(.malformedResult))
        XCTAssertEqual(r.routeNoul(.success(.choice(label: "move-0", confidenceMillionths: 1_000_000))), .fallback(.malformedResult))
        XCTAssertEqual(r.routeNoul(.success(.noul(trueMillionths: -1))), .fallback(.malformedResult))
        XCTAssertEqual(r.routeNoul(.success(.noul(trueMillionths: 1_000_001))), .fallback(.malformedResult))
    }

    func testLowConfidenceEscalatesOnly() throws {
        let route = try router(700_000).route(.success(.choice(label: "move-1", confidenceMillionths: 300_000)), menu: try menu(2))
        XCTAssertEqual(route, .escalate(.lowConfidence))
    }

    // MARK: full distribution routing

    private func fullAnswer(_ probabilities: [(String, Int)], label: String = "move-0",
                            confidence: Int = 800_000) -> Result<DecisionChoiceAnswer, any Error> {
        .success(DecisionChoiceAnswer(label: label, confidenceMillionths: confidence,
                                     probabilities: probabilities.map { DecisionLabelProbability(label: $0.0, millionths: $0.1) }))
    }

    func testFullChoiceThresholdsAndExactCandidate() throws {
        let m = try menu(2)
        let distribution = [("move-1", 200_000), ("move-0", 800_000)] // Order is immaterial.
        for threshold in [0, 799_999, 800_000] {
            XCTAssertEqual(try router(threshold).routeChoice(fullAnswer(distribution), menu: m), .act(m.candidates[0]))
        }
        XCTAssertEqual(try router(800_001).routeChoice(fullAnswer(distribution), menu: m), .escalate(.lowConfidence))
        XCTAssertEqual(try router(1_000_000).routeChoice(fullAnswer(distribution), menu: m), .escalate(.lowConfidence))
        // Confidence is an independent reported field, not derived from the distribution.
        XCTAssertEqual(try router(1_000_000).routeChoice(fullAnswer(distribution, confidence: 1_000_000), menu: m), .act(m.candidates[0]))
        XCTAssertEqual(try router(0).routeChoice(fullAnswer(distribution, confidence: 0), menu: m), .act(m.candidates[0]))
        XCTAssertEqual(try router(0).routeChoice(.failure(Boom()), menu: m), .fallback(.backendError))
        XCTAssertEqual(try router(0).routeChoice(fullAnswer(distribution, label: "missing"), menu: m), .fallback(.unofferedChoice))
    }

    func testFullChoiceMalformedDistributionsNeverSelect() throws {
        let m = try menu(2)
        let r = try router(0)
        let malformed: [[(String, Int)]] = [
            [], [("move-0", 1_000_000)],
            [("move-0", 1_000_000), ("move-1", 0), ("extra", 0)],
            [("move-0", 500_000), ("extra", 500_000)],
            [("move-0", 500_000), ("move-0", 500_000)],
            [("", 0), ("move-1", 1_000_000)],
            [("move-0 ", 0), ("move-1", 1_000_000)],
            [("move-0", 400_000), ("move-1", 599_999)],
            [("move-0", 400_000), ("move-1", 600_001)],
            [("move-0", -1), ("move-1", 1_000_000)],
            [("move-0", 1_000_001), ("move-1", 0)],
            [("move-0", Int.max), ("move-1", Int.max)],
            [("move-0", Int.min), ("move-1", 0)],
        ]
        for distribution in malformed {
            XCTAssertEqual(r.routeChoice(fullAnswer(distribution), menu: m), .fallback(.malformedResult), "\(distribution)")
            // Shape validation precedes selected-label lookup and low-confidence routing.
            XCTAssertEqual(r.routeChoice(fullAnswer(distribution, label: "missing", confidence: 0), menu: m), .fallback(.malformedResult))
        }
        for confidence in [-1, 1_000_001, Int.min, Int.max] {
            XCTAssertEqual(r.routeChoice(fullAnswer([("move-0", 0), ("move-1", 1_000_000)], confidence: confidence), menu: m), .fallback(.malformedResult))
        }
    }

    func testFullChoiceUnicodeLabelsAreByteExact() throws {
        let composed = "\u{e9}"
        let decomposed = "e\u{301}"
        let m = try LegalMenu([DecisionCandidate(label: composed, value: 0), DecisionCandidate(label: decomposed, value: 1)])
        let r = try router(0)
        let distribution = [(decomposed, 600_000), (composed, 400_000)]
        for (label, value) in [(composed, 0), (decomposed, 1)] {
            XCTAssertEqual(r.routeChoice(fullAnswer(distribution, label: label), menu: m), .act(m.candidates[value]))
        }
        XCTAssertEqual(r.routeChoice(fullAnswer([(composed, 500_000), (composed, 500_000)], label: composed), menu: m), .fallback(.malformedResult))
        // A canonically equivalent spelling cannot stand in for an absent byte label.
        let other = try LegalMenu([DecisionCandidate(label: composed, value: 0), DecisionCandidate(label: "other", value: 1)])
        XCTAssertEqual(r.routeChoice(fullAnswer([(decomposed, 600_000), ("other", 400_000)], label: composed), menu: other), .fallback(.malformedResult))
        XCTAssertEqual(r.routeChoice(fullAnswer([(composed, 600_000), ("other", 400_000)], label: decomposed), menu: other), .fallback(.unofferedChoice))
    }

    func testFullChoiceMaximumMenuAndZeroProbabilities() throws {
        let m = try menu(255)
        let distribution = m.labels.enumerated().map { ($0.element, $0.offset == 254 ? 1_000_000 : 0) }
        XCTAssertEqual(try router(1_000_000).routeChoice(fullAnswer(distribution, label: "move-254", confidence: 1_000_000), menu: m), .act(m.candidates[254]))
        XCTAssertEqual(try router(0).routeChoice(fullAnswer(m.labels.map { ($0, 1_000_000) }), menu: m), .fallback(.malformedResult))
    }

    func testFullChoiceNeverExecutesCallbacksOnAnyRoute() throws {
        let effects = Effects()
        let m = try LegalMenu([
            DecisionCandidate<() -> Void>(label: "move-0", value: { effects.calls += 1 }),
            DecisionCandidate<() -> Void>(label: "move-1", value: { effects.calls += 1 }),
        ])
        let r = try router(800_000)
        let distribution = [("move-0", 800_000), ("move-1", 200_000)]
        guard case .act = r.routeChoice(fullAnswer(distribution), menu: m) else { return XCTFail("expected selection") }
        guard case .escalate = r.routeChoice(fullAnswer(distribution, confidence: 0), menu: m) else { return XCTFail("expected escalation") }
        guard case .fallback = r.routeChoice(fullAnswer([]), menu: m) else { return XCTFail("expected malformed fallback") }
        _ = r.routeChoice(fullAnswer(distribution, label: "missing"), menu: m)
        _ = r.routeChoice(.failure(Boom()), menu: m)
        XCTAssertEqual(effects.calls, 0)
    }

    // MARK: thresholds

    func testThresholdBoundaryMinusOneEqualPlusOne() throws {
        let m = try menu(2)
        let t = 600_000
        let r = try router(t)
        XCTAssertEqual(r.route(.success(.choice(label: "move-0", confidenceMillionths: t - 1)), menu: m), .escalate(.lowConfidence))
        XCTAssertEqual(r.route(.success(.choice(label: "move-0", confidenceMillionths: t)), menu: m), .act(m.candidates[0]))
        XCTAssertEqual(r.route(.success(.choice(label: "move-0", confidenceMillionths: t + 1)), menu: m), .act(m.candidates[0]))
    }

    func testProbabilityBoundsAndInvalidThresholdsRejected() throws {
        XCTAssertEqual(try DecisionProbability(millionths: 0).millionths, 0)
        XCTAssertEqual(try DecisionProbability(millionths: 1_000_000).millionths, 1_000_000)
        for bad in [-1, 1_000_001, Int.min, Int.max] {
            XCTAssertThrowsError(try DecisionProbability(millionths: bad)) { XCTAssertEqual($0 as? DecisionError, .invalidProbability) }
            XCTAssertThrowsError(try DecisionRouter(thresholdMillionths: bad)) { XCTAssertEqual($0 as? DecisionError, .invalidProbability) }
        }
        let m = try menu(2)
        // Threshold 0 acts on any valid confidence; threshold 1_000_000 needs exactly certain.
        XCTAssertEqual(try router(0).route(.success(.choice(label: "move-1", confidenceMillionths: 0)), menu: m), .act(m.candidates[1]))
        XCTAssertEqual(try router(1_000_000).route(.success(.choice(label: "move-1", confidenceMillionths: 999_999)), menu: m), .escalate(.lowConfidence))
        XCTAssertEqual(try router(1_000_000).route(.success(.choice(label: "move-1", confidenceMillionths: 1_000_000)), menu: m), .act(m.candidates[1]))
    }

    // MARK: Noul

    func testConfidentFalseNoulIsNotApproval() throws {
        let r = try router(900_000)
        let falseRoute = r.routeNoul(.success(.noul(trueMillionths: 50_000)))
        XCTAssertEqual(falseRoute, .confident(verdict: false))
        XCTAssertFalse(falseRoute.isApproval)
        let trueRoute = r.routeNoul(.success(.noul(trueMillionths: 950_000)))
        XCTAssertEqual(trueRoute, .confident(verdict: true))
        XCTAssertTrue(trueRoute.isApproval)
        // Escalation and fallback are never approval either.
        XCTAssertFalse(r.routeNoul(.success(.noul(trueMillionths: 600_000))).isApproval)
        XCTAssertFalse(r.routeNoul(.failure(Boom())).isApproval)
    }

    func testNoulThresholdBoundaryUsesCertaintyOfEitherSide() throws {
        let r = try router(900_000)
        XCTAssertEqual(r.routeNoul(.success(.noul(trueMillionths: 899_999))), .escalate(.lowConfidence))
        XCTAssertEqual(r.routeNoul(.success(.noul(trueMillionths: 900_000))), .confident(verdict: true))
        XCTAssertEqual(r.routeNoul(.success(.noul(trueMillionths: 900_001))), .confident(verdict: true))
        XCTAssertEqual(r.routeNoul(.success(.noul(trueMillionths: 100_001))), .escalate(.lowConfidence))
        XCTAssertEqual(r.routeNoul(.success(.noul(trueMillionths: 100_000))), .confident(verdict: false))
        XCTAssertEqual(r.routeNoul(.success(.noul(trueMillionths: 99_999))), .confident(verdict: false))
        // A tie is ambiguous at EVERY threshold, not a confident rejection.
        for threshold in [0, 499_999, 500_000, 500_001, 1_000_000] {
            let tie = try router(threshold).routeNoul(.success(.noul(trueMillionths: 500_000)))
            XCTAssertEqual(tie, .escalate(.lowConfidence))
            XCTAssertFalse(tie.isApproval)
        }
        XCTAssertEqual(try router(0).routeNoul(.success(.noul(trueMillionths: 499_999))), .confident(verdict: false))
        XCTAssertEqual(try router(0).routeNoul(.success(.noul(trueMillionths: 500_001))), .confident(verdict: true))
    }

    // MARK: example

    /// Working local example: a caller-supplied recorded answer routes a legal menu. No network,
    /// backend or provider is involved; the caller executes the returned candidate itself.
    func testRecordedAnswerExample() throws {
        enum Move: Equatable { case attack, defend, retreat }
        let menu = try LegalMenu([
            DecisionCandidate(label: "attack the north gate", value: Move.attack),
            DecisionCandidate(label: "hold the wall", value: Move.defend),
            DecisionCandidate(label: "fall back to the keep", value: Move.retreat),
        ])
        let router = try DecisionRouter(thresholdMillionths: 750_000)
        let scriptedBaseline = Move.defend

        // Answers as they would appear in a journal-recorded decide result.
        let recorded: [Result<DecisionAnswer, any Error>] = [
            .success(.choice(label: "fall back to the keep", confidenceMillionths: 820_000)),
            .success(.choice(label: "attack the north gate", confidenceMillionths: 400_000)),
            .success(.choice(label: "charge the south gate", confidenceMillionths: 990_000)),
            .failure(Boom()),
        ]
        var moves: [Move] = []
        var escalations = 0
        for answer in recorded {
            switch router.route(answer, menu: menu) {
            case .act(let candidate): moves.append(candidate.value)
            case .fallback: moves.append(scriptedBaseline)
            case .escalate: escalations += 1; moves.append(scriptedBaseline)
            }
        }
        XCTAssertEqual(moves, [.retreat, .defend, .defend, .defend])
        XCTAssertEqual(escalations, 1)
    }
}
