import XCTest
@testable import CogletSurface

final class CompositeScoreTests: XCTestCase {
    private func component(_ id: String, _ weight: Int64 = 1) -> CompositeScoreComponent {
        CompositeScoreComponent(id: id, weight: weight)
    }

    private func value(_ id: String, _ p: Int) -> CompositeScoreValue {
        CompositeScoreValue(id: id, answer: .noul(trueMillionths: p))
    }

    private func fails<T>(_ error: CompositeScoreError, _ body: () throws -> T,
                          file: StaticString = #filePath, line: UInt = #line) {
        XCTAssertThrowsError(try body(), file: file, line: line) {
            XCTAssertEqual($0 as? CompositeScoreError, error, file: file, line: line)
        }
    }

    func testCardinalityBoundaries() throws {
        fails(.invalidComponentCount) { try CompositeScore([]) }
        for count in [1, 255] {
            let scorer = try CompositeScore((0..<count).map { component("\($0)") })
            XCTAssertEqual(try scorer.score(.success((0..<count).map { value("\($0)", 1_000_000) })).millionths,
                           1_000_000)
        }
        fails(.invalidComponentCount) { try CompositeScore((0..<256).map { component("\($0)") }) }
    }

    func testIDByteBounds() throws {
        fails(.invalidID) { try CompositeScore([component("")]) }
        for id in [String(repeating: "a", count: 1024), String(repeating: "é", count: 512)] {
            let scorer = try CompositeScore([component(id)])
            XCTAssertEqual(try scorer.score(.success([value(id, 7)])).millionths, 7)
        }
        for id in [String(repeating: "a", count: 1025), String(repeating: "é", count: 513)] {
            fails(.invalidID) { try CompositeScore([component(id)]) }
        }
    }

    func testUnicodeIDsUseExactBytes() throws {
        let composed = "\u{e9}"
        let decomposed = "e\u{301}"
        XCTAssertEqual(composed, decomposed) // Swift equality normalizes; our lookup must not.
        let scorer = try CompositeScore([component(composed, 1), component(decomposed, 2)])
        XCTAssertEqual(try scorer.score(.success([value(decomposed, 1_000_000), value(composed, 0)])).millionths,
                       666_666)
        let onlyComposed = try CompositeScore([component(composed)])
        fails(.malformedAnswer) { try onlyComposed.score(.success([value(decomposed, 1)])) }
        fails(.duplicateID) { try CompositeScore([component(composed), component(composed)]) }
        let exact = try CompositeScore([component("A"), component("a"), component(" a"), component("a ")])
        XCTAssertEqual(try exact.score(.success([value("A", 0), value("a", 0), value(" a", 0), value("a ", 4)])).millionths, 1)
    }

    func testUnequalWeightFloorAfterSum() throws {
        let scorer = try CompositeScore([component("a", 2), component("b", 3)])
        // (333333*2 + 666667*3) / 5 = 533333.4, floor -> 533333.
        XCTAssertEqual(try scorer.score(.success([value("a", 333_333), value("b", 666_667)])).millionths,
                       533_333)
        let thirds = try CompositeScore([component("a", 1), component("b", 2)])
        XCTAssertEqual(try thirds.score(.success([value("a", 0), value("b", 1)])).millionths, 0)
        XCTAssertEqual(try thirds.score(.success([value("a", 1), value("b", 1)])).millionths, 1)
    }

    func testProbabilityBoundariesAreNotDistribution() throws {
        let scorer = try CompositeScore([component("a"), component("b")])
        for p in [0, 1, 999_999, 1_000_000] {
            XCTAssertEqual(try scorer.score(.success([value("a", p), value("b", p)])).millionths, p)
        }
        for p in [Int.min, -1, 1_000_001, Int.max] {
            fails(.malformedAnswer) { try scorer.score(.success([value("a", p), value("b", 0)])) }
        }
    }

    func testInvalidWeightsAndZeroTotalRejected() throws {
        for weight: Int64 in [Int64.min, -1, 0] {
            fails(.invalidWeight) { try CompositeScore([component("a", weight)]) }
            fails(.invalidWeight) { try CompositeScore([component("a", 1), component("b", weight)]) }
        }
        fails(.invalidWeight) { try CompositeScore([component("a", 0), component("b", 0)]) }
    }

    func testCheckedWeightProductAndSumOverflow() throws {
        fails(.overflow) { try CompositeScore([component("a", Int64.max), component("b", 1)]) }
        let max = try CompositeScore([component("a", Int64.max)])
        XCTAssertEqual(try max.score(.success([value("a", 0)])).millionths, 0)
        XCTAssertEqual(try max.score(.success([value("a", 1)])).millionths, 1)
        fails(.overflow) { try max.score(.success([value("a", 2)])) }
        let half = Int64.max / 2
        let sums = try CompositeScore([component("a", half), component("b", half)])
        // Both products fit, total weight fits, but product sum does not.
        fails(.overflow) { try sums.score(.success([value("a", 2), value("b", 2)])) }
        let limit = Int64.max / 1_000_000
        let boundary = try CompositeScore([component("a", limit)])
        XCTAssertEqual(try boundary.score(.success([value("a", 1_000_000)])).millionths, 1_000_000)
        let beyond = try CompositeScore([component("a", limit + 1)])
        fails(.overflow) { try beyond.score(.success([value("a", 1_000_000)])) }
    }

    func testDuplicateMissingAndExtraValues() throws {
        fails(.duplicateID) { try CompositeScore([component("a"), component("a", 2)]) }
        let scorer = try CompositeScore([component("a"), component("b")])
        for values in [[], [value("a", 1)], [value("a", 1), value("a", 2)],
                       [value("a", 1), value("c", 2)],
                       [value("a", 1), value("b", 2), value("c", 3)],
                       [value("", 1), value("b", 2)],
                       [value(String(repeating: "x", count: 1025), 1), value("b", 2)]] {
            fails(.malformedAnswer) { try scorer.score(.success(values)) }
        }
    }

    func testBackendAndWrongAnswerKindRefused() throws {
        enum Backend: Error { case unavailable }
        let scorer = try CompositeScore([component("a")])
        fails(.backendError) { try scorer.score(.failure(Backend.unavailable)) }
        let choice = CompositeScoreValue(id: "a", answer: .choice(label: "a", confidenceMillionths: 1_000_000))
        fails(.malformedAnswer) { try scorer.score(.success([choice])) }
        XCTAssertEqual(try scorer.score(.success([value("a", 123)])).millionths, 123)
    }

    func testOrderingInvarianceAndReplay() throws {
        let components = [component("a", 3), component("b", 5), component("c", 7)]
        let values = [value("c", 123_456), value("a", 999_999), value("b", 654_321)]
        let expected = (123_456 * 7 + 999_999 * 3 + 654_321 * 5) / 15
        let orders = [[0, 1, 2], [0, 2, 1], [1, 0, 2], [1, 2, 0], [2, 0, 1], [2, 1, 0]]
        for c in orders {
            let scorer = try CompositeScore(c.map { components[$0] })
            for v in orders {
                for _ in 0..<3 {
                    XCTAssertEqual(try scorer.score(.success(v.map { values[$0] })).millionths, expected)
                }
            }
        }
    }

    func testInputOwnershipOnSuccessAndFailure() throws {
        var components = [component("a", 2), component("b", 3)]
        let originalComponents = components
        let scorer = try CompositeScore(components)
        var values = [value("a", 333_333), value("b", 666_667)]
        let originalValues = values
        _ = try scorer.score(.success(values))
        XCTAssertEqual(components, originalComponents)
        XCTAssertEqual(values, originalValues)
        components[0] = component("other", 10)
        values[0] = value("other", 1)
        XCTAssertEqual(scorer.components, originalComponents)
        fails(.malformedAnswer) { try scorer.score(.success(values)) }
        XCTAssertEqual(values[0].id, "other")
        XCTAssertEqual(try scorer.score(.success(originalValues)).millionths, 533_333)
    }
}
