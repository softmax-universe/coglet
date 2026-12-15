import XCTest
import CogletSurface

final class ScoreTests: XCTestCase {
    private struct Boom: Swift.Error {}

    private func levels(_ count: Int = 3) throws -> OrderedScore<Int> {
        try OrderedScore((0..<count).map { ScoreLevel(label: "level-\($0)", value: $0 * 10) })
    }

    private func answer(_ ordinal: Int = 1, confidence: Int = 800_000,
                        entries: [ScoreProbabilityEntry]? = nil) -> ScoreAnswer {
        ScoreAnswer(ordinal: ordinal, probabilities: entries ?? [
            .init(label: "level-2", millionths: 200_000),
            .init(label: "level-0", millionths: 300_000),
            .init(label: "level-1", millionths: 500_000),
        ], confidenceMillionths: confidence)
    }

    private func route(_ answer: ScoreAnswer, threshold: Int = 800_000) throws -> ScoreRoute<Int> {
        try ScoreRouter(thresholdMillionths: threshold).route(.success(answer), levels: levels())
    }

    func testCallerOrderAndZeroBasedOrdinal() throws {
        let offered = try OrderedScore([
            ScoreLevel(label: "z-low", value: 7), ScoreLevel(label: "a-high", value: 8),
        ])
        for ordinal in 0...1 {
            let recorded = ScoreAnswer(ordinal: ordinal, probabilities: [
                .init(label: "a-high", millionths: 0), .init(label: "z-low", millionths: 1_000_000),
            ], confidenceMillionths: 900_000)
            guard case .selected(let selected) = try ScoreRouter(thresholdMillionths: 800_000)
                .route(.success(recorded), levels: offered) else { return XCTFail("expected selection") }
            XCTAssertEqual(selected.ordinal, ordinal)
            XCTAssertEqual(selected.level, offered.levels[ordinal])
            XCTAssertEqual(selected.probabilities.map(\.millionths), [1_000_000, 0])
            XCTAssertEqual(selected.confidence.millionths, 900_000)
        }
        // Host semantics do not require argmax selection or confidence == selected probability.
    }

    func testLevelCountBounds() throws {
        for count in [0, 1, 256] {
            XCTAssertThrowsError(try levels(count)) {
                XCTAssertEqual($0 as? ScoreError, .invalidLevelCount(count))
            }
        }
        XCTAssertEqual(try levels(2).labels, ["level-0", "level-1"])
        let maximum = try levels(255)
        let entries = maximum.labels.enumerated().map {
            ScoreProbabilityEntry(label: $0.element, millionths: $0.offset == 254 ? 1_000_000 : 0)
        }
        let router = try ScoreRouter(thresholdMillionths: 0)
        guard case .selected(let selected) = router.route(.success(ScoreAnswer(
            ordinal: 254, probabilities: entries, confidenceMillionths: 0)), levels: maximum) else {
            return XCTFail("last valid ordinal must select")
        }
        XCTAssertEqual(selected.ordinal, 254)
        XCTAssertEqual(selected.level.value, 2540)
        XCTAssertEqual(selected.probabilities.count, 255)
        XCTAssertEqual(router.route(.success(ScoreAnswer(ordinal: 255, probabilities: entries,
                                                        confidenceMillionths: 0)), levels: maximum),
                       .fallback(.malformedResult))
    }

    func testLabelBoundsUseUTF8Bytes() throws {
        for label in ["", String(repeating: "a", count: 1025), String(repeating: "é", count: 513)] {
            XCTAssertThrowsError(try OrderedScore([ScoreLevel(label: label, value: 0),
                                                   ScoreLevel(label: "other", value: 1)])) {
                XCTAssertEqual($0 as? ScoreError, .invalidLabel)
            }
        }
        for label in [String(repeating: "a", count: 1024), String(repeating: "é", count: 512)] {
            XCTAssertNoThrow(try OrderedScore([ScoreLevel(label: label, value: 0),
                                               ScoreLevel(label: "other", value: 1)]))
        }
        XCTAssertThrowsError(try OrderedScore([ScoreLevel(label: "same", value: 0),
                                               ScoreLevel(label: "same", value: 1)])) {
            XCTAssertEqual($0 as? ScoreError, .duplicateLabel("same"))
        }
    }

    func testUnicodeLabelsAreByteExact() throws {
        let composed = "\u{e9}"
        let decomposed = "e\u{301}"
        XCTAssertEqual(composed, decomposed) // Swift String equality normalizes.
        let offered = try OrderedScore([ScoreLevel(label: composed, value: 0),
                                        ScoreLevel(label: decomposed, value: 1)])
        let router = try ScoreRouter(thresholdMillionths: 0)
        let recorded = ScoreAnswer(ordinal: 1, probabilities: [
            .init(label: decomposed, millionths: 700_000), .init(label: composed, millionths: 300_000),
        ], confidenceMillionths: 1_000_000)
        guard case .selected(let selected) = router.route(.success(recorded), levels: offered) else {
            return XCTFail("distinct UTF-8 labels must survive")
        }
        XCTAssertEqual(Array(selected.level.label.utf8), Array(decomposed.utf8))
        XCTAssertEqual(selected.probabilities.map(\.millionths), [300_000, 700_000])
        let wrongSpelling = try OrderedScore([ScoreLevel(label: composed, value: 0),
                                             ScoreLevel(label: "other", value: 1)])
        XCTAssertEqual(router.route(.success(ScoreAnswer(ordinal: 0, probabilities: [
            .init(label: decomposed, millionths: 1_000_000), .init(label: "other", millionths: 0),
        ], confidenceMillionths: 1_000_000)), levels: wrongSpelling), .fallback(.malformedResult))
    }

    func testMalformedOrdinalsAndConfidenceFallBack() throws {
        for ordinal in [Int.min, -1, 3, 255, 256, Int.max] {
            XCTAssertEqual(try route(answer(ordinal), threshold: 0), .fallback(.malformedResult))
        }
        for confidence in [Int.min, -1, 1_000_001, Int.max] {
            XCTAssertEqual(try route(answer(confidence: confidence), threshold: 0), .fallback(.malformedResult))
        }
    }

    func testDistributionMustCoverEveryLevelExactlyOnceAndSumExactly() throws {
        let valid = answer().probabilities
        let malformed: [[ScoreProbabilityEntry]] = [
            [], Array(valid.dropLast()), valid + [.init(label: "extra", millionths: 0)],
            [.init(label: "level-0", millionths: 1_000_000),
             .init(label: "level-0", millionths: 0), .init(label: "level-2", millionths: 0)],
            [.init(label: "level-0", millionths: 1_000_000),
             .init(label: "level-1", millionths: 0), .init(label: "extra", millionths: 0)],
            [.init(label: "level-0", millionths: 999_999),
             .init(label: "level-1", millionths: 0), .init(label: "level-2", millionths: 0)],
            [.init(label: "level-0", millionths: 1_000_000),
             .init(label: "level-1", millionths: 1), .init(label: "level-2", millionths: 0)],
        ]
        for entries in malformed {
            // Even low confidence cannot hide a malformed distribution.
            XCTAssertEqual(try route(answer(confidence: 0, entries: entries)), .fallback(.malformedResult))
        }
        for label in ["", "LEVEL-0", "level-0 ", "level-0\u{0}"] {
            var entries = valid
            entries[1] = .init(label: label, millionths: 300_000)
            XCTAssertEqual(try route(answer(entries: entries)), .fallback(.malformedResult))
        }
    }

    func testDistributionProbabilityBoundsAndOverflowInputs() throws {
        for bad in [Int.min, -1, 1_000_001, Int.max] {
            for position in 0..<3 {
                var entries = answer().probabilities
                entries[position] = .init(label: entries[position].label, millionths: bad)
                XCTAssertEqual(try route(answer(entries: entries)), .fallback(.malformedResult))
            }
        }
        let overflowing = (0..<3).map { ScoreProbabilityEntry(label: "level-\($0)", millionths: Int.max) }
        XCTAssertEqual(try route(answer(entries: overflowing)), .fallback(.malformedResult))
    }

    func testThresholdBoundariesAndConfiguration() throws {
        for bad in [Int.min, -1, 1_000_001, Int.max] {
            XCTAssertThrowsError(try ScoreRouter(thresholdMillionths: bad)) {
                XCTAssertEqual($0 as? DecisionError, .invalidProbability)
            }
        }
        XCTAssertEqual(try route(answer(confidence: 799_999)), .fallback(.lowConfidence))
        for confidence in [800_000, 800_001] {
            guard case .selected = try route(answer(confidence: confidence)) else {
                return XCTFail("equality must meet threshold")
            }
        }
        guard case .selected = try route(answer(confidence: 0), threshold: 0) else {
            return XCTFail("zero threshold accepts valid zero confidence")
        }
        XCTAssertEqual(try route(answer(confidence: 999_999), threshold: 1_000_000), .fallback(.lowConfidence))
        guard case .selected = try route(answer(confidence: 1_000_000), threshold: 1_000_000) else {
            return XCTFail("certain meets maximum threshold")
        }
        XCTAssertEqual(ScoreRouter(threshold: try DecisionProbability(millionths: 123)).threshold.millionths, 123)
    }

    func testInputArraysAreValueOwnedAndReturnedReferenceIsCallerOwned() throws {
        final class Token {}
        let first = Token(), second = Token()
        var input = [ScoreLevel(label: "low", value: first), ScoreLevel(label: "high", value: second)]
        let offered = try OrderedScore(input)
        input[1] = ScoreLevel(label: "changed", value: Token())
        var labels = offered.labels
        labels[1] = "changed-again"
        var entries = [ScoreProbabilityEntry(label: "low", millionths: 0),
                       ScoreProbabilityEntry(label: "high", millionths: 1_000_000)]
        let recorded = ScoreAnswer(ordinal: 1, probabilities: entries, confidenceMillionths: 900_000)
        entries[1] = .init(label: "changed", millionths: -1)
        let router = try ScoreRouter(thresholdMillionths: 800_000)
        guard case .selected(let selected) = router.route(.success(recorded), levels: offered) else {
            return XCTFail("caller mutations must not alter recorded values")
        }
        XCTAssertTrue(selected.level.value === second)
        XCTAssertEqual(selected.level.label, "high")
        XCTAssertEqual(selected.probabilities.map(\.millionths), [0, 1_000_000])
    }

    func testNoCallbacksEffectsOrAutomaticFallbackExecution() throws {
        var calls = 0
        let offered = try OrderedScore([
            ScoreLevel<() -> Void>(label: "low", value: { calls += 1 }),
            ScoreLevel<() -> Void>(label: "high", value: { calls += 1 }),
        ])
        let recorded = ScoreAnswer(ordinal: 1, probabilities: [
            .init(label: "low", millionths: 0), .init(label: "high", millionths: 1_000_000),
        ], confidenceMillionths: 900_000)
        let router = try ScoreRouter(thresholdMillionths: 800_000)
        _ = router.route(.success(recorded), levels: offered)
        if case .fallback(.backendError) = router.route(.failure(Boom()), levels: offered) {} else {
            XCTFail("backend error must be explicit fallback")
        }
        _ = try ScoreRouter(thresholdMillionths: 1_000_000).route(.success(recorded), levels: offered)
        _ = router.route(.success(ScoreAnswer(ordinal: -1, probabilities: [], confidenceMillionths: 0)), levels: offered)
        XCTAssertEqual(calls, 0)
        guard case .selected(let selected) = router.route(.success(recorded), levels: offered) else {
            return XCTFail("expected selection")
        }
        selected.level.value() // Only the caller can execute it.
        XCTAssertEqual(calls, 1)
    }
}
