import XCTest
import CogletSurface

final class WeightedScoreTests: XCTestCase {
    private struct Boom: Error {}

    private func levels(_ count: Int = 3) throws -> OrderedScore<Int> {
        try OrderedScore((0..<count).map { ScoreLevel(label: "L\($0)", value: 999 - $0) })
    }

    private func criterion(_ count: Int = 3, weight: Int64 = 1,
                           reverse: Bool = false, threshold: Int = 800_000) throws -> WeightedScoreCriterion<Int> {
        try WeightedScoreCriterion(levels: levels(count), weight: weight,
                                   normalization: reverse ? .ordinalLowerIsBetter : .ordinalHigherIsBetter,
                                   threshold: DecisionProbability(millionths: threshold))
    }

    private func answer(_ ordinal: Int, count: Int = 3, confidence: Int = 800_000) -> ScoreAnswer {
        ScoreAnswer(ordinal: ordinal, probabilities: (0..<count).reversed().map {
            .init(label: "L\($0)", millionths: $0 == 0 ? 1_000_000 : 0)
        }, confidenceMillionths: confidence)
    }

    private func candidate(_ name: String = "candidate", _ ordinals: [Int],
                           counts: [Int]? = nil, confidence: Int = 800_000) -> WeightedScoreCandidate<String> {
        .init(value: name, answers: ordinals.enumerated().map {
            .success(answer($0.element, count: counts?[$0.offset] ?? 3, confidence: confidence))
        })
    }

    private func ranked<Value>(_ outcome: WeightedScoreOutcome<Value>,
                               file: StaticString = #filePath, line: UInt = #line) throws -> [WeightedScoreRanked<Value>] {
        guard case .ranked(let result) = outcome else {
            XCTFail("expected complete ranking", file: file, line: line)
            throw Boom()
        }
        return result
    }

    func testExplicitNormalizationVariedScalesAndWeights() throws {
        let composer = try WeightedScore([criterion(3, weight: 2), criterion(5, weight: 3, reverse: true)])
        let result = try ranked(composer.rank([
            candidate("a", [1, 1], counts: [3, 5]), candidate("b", [2, 4], counts: [3, 5]),
        ]))
        XCTAssertEqual(result.map(\.value), ["a", "b"])
        XCTAssertEqual(result.map(\.weightedTotal), [3_250_000, 2_000_000])
        XCTAssertEqual(result.map { $0.score.millionths }, [650_000, 400_000])
        XCTAssertEqual(composer.totalWeight, 5)
        // Opaque level values descend; only explicit ordinal direction matters.
    }

    func testNormalizationFloorsBeforeWeightingAndReversal() throws {
        let composer = try WeightedScore([criterion(4, weight: 2), criterion(4, reverse: true)])
        let result = try ranked(composer.rank([candidate("a", [1, 1], counts: [4, 4])]))
        XCTAssertEqual(result[0].weightedTotal, 1_333_332) // 2*333333 + 666666
        XCTAssertEqual(result[0].score.millionths, 444_444)
    }

    func testExactTotalsRankBeforeRoundedMeansAndCallerOrderTies() throws {
        let composer = try WeightedScore([criterion(2), criterion(2, weight: 1_000_000)])
        let result = try ranked(composer.rank([
            candidate("zero", [0, 0], counts: [2, 2]),
            candidate("first", [1, 0], counts: [2, 2]),
            candidate("second", [1, 0], counts: [2, 2]),
        ]))
        XCTAssertEqual(result.map(\.value), ["first", "second", "zero"])
        XCTAssertEqual(result.map(\.callerIndex), [1, 2, 0])
        XCTAssertEqual(result.map { $0.score.millionths }, [0, 0, 0])
        XCTAssertEqual(result.map(\.weightedTotal), [1_000_000, 1_000_000, 0])
        for _ in 0..<50 {
            XCTAssertEqual(try ranked(composer.rank([
                candidate("z", [1, 0], counts: [2, 2]), candidate("a", [1, 0], counts: [2, 2]),
            ])).map(\.value), ["z", "a"])
        }
    }

    func testZeroNegativeAndOverflowWeightsAreRejected() throws {
        for weight: Int64 in [0, -1, Int64.min] {
            XCTAssertThrowsError(try WeightedScore([criterion(weight: weight)])) {
                XCTAssertEqual($0 as? WeightedScoreError, .invalidWeight(index: 0))
            }
        }
        for weights: [Int64] in [[Int64.max], [Int64.max, 1], [Int64.max / 1_000_000, 1]] {
            XCTAssertThrowsError(try WeightedScore(weights.map { try criterion(weight: $0) })) {
                XCTAssertEqual($0 as? WeightedScoreError, .arithmeticOverflow)
            }
        }
        let maximum = Int64.max / 1_000_000
        let composer = try WeightedScore([criterion(weight: maximum)])
        let result = try ranked(composer.rank([candidate("max", [2])]))
        XCTAssertEqual(result[0].weightedTotal, maximum * 1_000_000)
        XCTAssertEqual(result[0].score.millionths, 1_000_000)
    }

    func testFiniteBoundsAndAnswerCoverage() throws {
        for count in [0, 256] {
            XCTAssertThrowsError(try WeightedScore((0..<count).map { _ in try criterion() })) {
                XCTAssertEqual($0 as? WeightedScoreError, .invalidCriterionCount(count))
            }
        }
        let composer = try WeightedScore([criterion()])
        for count in [0, 256] {
            XCTAssertEqual(composer.rank((0..<count).map { _ in candidate("a", [0]) }),
                           .refused(.invalidCandidateCount(count)))
        }
        for ordinals in [[], [0, 1]] {
            XCTAssertEqual(composer.rank([candidate("a", ordinals)]), .refused(.answerCount(candidate: 0)))
        }
        let maximum = try WeightedScore((0..<255).map { _ in try criterion(255) })
        let candidates = (0..<255).map { candidate("\($0)", Array(repeating: 254, count: 255),
                                                  counts: Array(repeating: 255, count: 255)) }
        let result = try ranked(maximum.rank(candidates))
        XCTAssertEqual(result.count, 255)
        XCTAssertEqual(result.map(\.callerIndex), Array(0..<255))
        XCTAssertTrue(result.allSatisfy { $0.score.millionths == 1_000_000 })
    }

    func testThresholdEqualityAndEndpoints() throws {
        let composer = try WeightedScore([criterion()])
        XCTAssertEqual(composer.rank([candidate("a", [1], confidence: 799_999)]),
                       .refused(.answer(candidate: 0, criterion: 0, reason: .lowConfidence)))
        for confidence in [800_000, 800_001, 1_000_000] {
            XCTAssertEqual(try ranked(composer.rank([candidate("a", [1], confidence: confidence)]))[0]
                .score.millionths, 500_000)
        }
        let permissive = try WeightedScore([criterion(threshold: 0)])
        XCTAssertEqual(try ranked(permissive.rank([candidate("zero", [0], confidence: 0)]))[0]
            .score.millionths, 0)
        let strict = try WeightedScore([criterion(threshold: 1_000_000)])
        XCTAssertEqual(strict.rank([candidate("a", [2], confidence: 999_999)]),
                       .refused(.answer(candidate: 0, criterion: 0, reason: .lowConfidence)))
        XCTAssertEqual(try ranked(strict.rank([candidate("a", [2], confidence: 1_000_000)]))[0]
            .score.millionths, 1_000_000)
    }

    func testMalformedAnswersReuseCompleteScoreValidation() throws {
        let composer = try WeightedScore([criterion()])
        var malformed = [ScoreAnswer]()
        for ordinal in [Int.min, -1, 3, Int.max] { malformed.append(answer(ordinal, confidence: 0)) }
        for confidence in [Int.min, -1, 1_000_001, Int.max] { malformed.append(answer(0, confidence: confidence)) }
        let entries = answer(1).probabilities
        var distributions: [[ScoreProbabilityEntry]] = [[], Array(entries.dropLast()), entries + [entries[0]],
            [.init(label: "L0", millionths: 1_000_000), .init(label: "L0", millionths: 0), .init(label: "L2", millionths: 0)],
            [.init(label: "L0", millionths: 999_999), .init(label: "L1", millionths: 0), .init(label: "L2", millionths: 0)]]
        for bad in [Int.min, -1, 1_000_001, Int.max] {
            distributions.append([.init(label: "L0", millionths: bad), entries[0], entries[1]])
        }
        for label in ["extra", "l0", "L0 ", "L0\u{0}"] {
            distributions.append([.init(label: label, millionths: 1_000_000), entries[0], entries[1]])
        }
        malformed += distributions.map { ScoreAnswer(ordinal: 1, probabilities: $0, confidenceMillionths: 0) }
        for answer in malformed {
            XCTAssertEqual(composer.rank([.init(value: "a", answers: [.success(answer)])]),
                           .refused(.answer(candidate: 0, criterion: 0, reason: .malformedResult)))
        }
    }

    func testBackendFailureAndDeterministicFirstRefusalNoPartialResult() throws {
        let composer = try WeightedScore([criterion(), criterion()])
        XCTAssertEqual(composer.rank([
            candidate("valid", [2, 2]),
            .init(value: "failed", answers: [.success(answer(1)), .failure(Boom())]),
            candidate("low", [1, 1], confidence: 0),
        ]), .refused(.answer(candidate: 1, criterion: 1, reason: .backendError)))
        XCTAssertEqual(composer.rank([
            candidate("low", [1, -1], confidence: 0),
            .init(value: "failed", answers: [.failure(Boom()), .failure(Boom())]),
        ]), .refused(.answer(candidate: 0, criterion: 0, reason: .lowConfidence)))
    }

    func testByteExactUnicodeLevelsAndOpaqueCallerValues() throws {
        final class Token {}
        let token = Token()
        let levels = try OrderedScore([ScoreLevel(label: "\u{e9}", value: 42),
                                       ScoreLevel(label: "e\u{301}", value: -42)])
        let composer = try WeightedScore([WeightedScoreCriterion(levels: levels, weight: 1,
            normalization: .ordinalHigherIsBetter, threshold: DecisionProbability(millionths: 0))])
        let answer = ScoreAnswer(ordinal: 1, probabilities: [.init(label: "\u{e9}", millionths: 0),
            .init(label: "e\u{301}", millionths: 1_000_000)], confidenceMillionths: 0)
        var input = [WeightedScoreCandidate(value: token, answers: [.success(answer)])]
        let result = try ranked(composer.rank(input))
        input.removeAll()
        XCTAssertTrue(result[0].value === token)
        XCTAssertEqual(result[0].score.millionths, 1_000_000)
    }

    func testDeterministicCrossLanguageIntegerFixtures() throws {
        // Language-neutral rows: level count, ordinal, reverse, weight, normalized.
        // Reference: (reverse ? n-1-ordinal : ordinal)*1000000 // (n-1).
        // Also verified using Python integer // arithmetic, no float conversion.
        let rows: [(Int, Int, Bool, Int64, Int64)] = [
            (2, 0, false, 3, 0), (2, 1, false, 7, 1_000_000),
            (4, 1, false, 2, 333_333), (4, 1, true, 3, 666_666),
            (7, 5, false, 11, 833_333), (255, 253, false, 13, 996_062),
            (255, 253, true, 17, 3_937),
        ]
        let composer = try WeightedScore(rows.map { try criterion($0.0, weight: $0.3, reverse: $0.2) })
        let result = try ranked(composer.rank([candidate("fixture", rows.map { $0.1 }, counts: rows.map { $0.0 })]))
        XCTAssertEqual(result[0].weightedTotal, 31_849_062)
        XCTAssertEqual(result[0].score.millionths, 568_733)
        for row in rows {
            let single = try WeightedScore([criterion(row.0, weight: row.3, reverse: row.2)])
            XCTAssertEqual(try ranked(single.rank([candidate("row", [row.1], counts: [row.0])]))[0]
                .weightedTotal, row.3 * row.4)
        }
    }
}
