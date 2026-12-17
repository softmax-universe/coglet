import Foundation
import XCTest
import CogletSurface

final class EmbeddingRecallTests: XCTestCase {
    private func record(_ id: String = "a", _ vector: [Double] = [1, 0],
                        base: Double = 0, weight: Double = 1) -> EmbeddingRecallRecord {
        EmbeddingRecallRecord(id: id, vector: vector, baseScore: base, weight: weight)
    }
    private func query(_ vector: [Double] = [1, 0], baseline: Double = 0,
                       weight: Double = 1, limit: Int = 8) -> EmbeddingRecallQuery {
        EmbeddingRecallQuery(vector: vector, baselineSimilarity: baseline, embeddingWeight: weight, limit: limit)
    }
    private func refuses(_ records: [EmbeddingRecallRecord], _ q: EmbeddingRecallQuery,
                         _ expected: EmbeddingRecallError, file: StaticString = #filePath, line: UInt = #line) {
        XCTAssertThrowsError(try EmbeddingRecall.select(records, query: q), file: file, line: line) {
            XCTAssertEqual($0 as? EmbeddingRecallError, expected, file: file, line: line)
        }
    }

    func testHandComputedRankingAndCallerWeights() throws {
        let records = [record("unit"), record("three-four", [3, 4], base: 1, weight: 2),
                       record("orthogonal", [0, 2], base: 3), record("opposite", [-2, 0])]
        let hits = try EmbeddingRecall.select(records, query: query(baseline: 0.5, weight: 10))
        XCTAssertEqual(hits.map(\.id), ["unit", "three-four", "orthogonal"])
        XCTAssertEqual(hits[0].score, 5)
        XCTAssertEqual(hits[1].similarity, 0.6, accuracy: 1e-14)
        XCTAssertEqual(hits[1].score, 4, accuracy: 1e-14)
        XCTAssertEqual(hits[2].score, 3)
    }

    func testBaselineExcludesEqualAndBelowWithoutRemovingBaseRelevance() throws {
        let records = [record("above"), record("equal", [0, 1]), record("below", [-1, 0]),
                       record("lexical", [-1, 0], base: 2)]
        let hits = try EmbeddingRecall.select(records, query: query())
        XCTAssertEqual(hits.map(\.id), ["lexical", "above"])
        XCTAssertEqual(hits.map(\.score), [2, 1])
        XCTAssertEqual(try EmbeddingRecall.select([record()], query: query(baseline: 1)), [])
        XCTAssertEqual(try EmbeddingRecall.select([record()], query: query(weight: 0)), [])
        XCTAssertEqual(try EmbeddingRecall.select([record(weight: 0)], query: query()), [])
        XCTAssertEqual(try EmbeddingRecall.select([record("x", [0, 1])], query: query(baseline: -1))[0].score, 1)
    }

    func testTopKRawUTF8TieOrderAndPermutation() throws {
        let ids = ["z", "é", "e\u{301}", "a", "0", "b", "c", "d", "e", "f"]
        let records = ids.map { record($0) }
        let expected = ids.sorted { $0.utf8.lexicographicallyPrecedes($1.utf8) }
        let hits = try EmbeddingRecall.select(records, query: query())
        XCTAssertEqual(hits.map { Array($0.id.utf8) }, expected.prefix(8).map { Array($0.utf8) })
        XCTAssertEqual(hits, try EmbeddingRecall.select(records.reversed(), query: query()))
        XCTAssertEqual(try EmbeddingRecall.select(records, query: query(limit: 1)).map(\.id), ["0"])
        XCTAssertEqual(try EmbeddingRecall.select(records, query: query(limit: 0)), [])
    }

    func testNonFiniteInputsIncludingUnselectedTailAreAtomicRefusals() {
        for bad: Double in [.nan, .infinity, -.infinity] {
            refuses([record("ok"), record("tail", [bad, 0])], query(limit: 0), .nonFinite)
            refuses([], query([1, bad]), .nonFinite)
            refuses([], query(baseline: bad), .nonFinite)
            refuses([], query(weight: bad), .nonFinite)
            refuses([record(base: bad)], query(), .nonFinite)
            refuses([record(weight: bad)], query(), .nonFinite)
        }
    }

    func testZeroVectorsDimensionsAndInvalidBounds() {
        refuses([], query([0, -0.0]), .zeroVector)
        refuses([record("ok"), record("zero", [0, 0])], query(limit: 0), .zeroVector)
        refuses([record("short", [1])], query(), .dimensionMismatch)
        refuses([record("empty", [])], query(), .dimensionMismatch)
        refuses([], query([]), .limit("dimensions"))
        refuses([], query(Array(repeating: 1, count: 4097)), .limit("dimensions"))
        for limit in [-1, 9, Int.max] { refuses([], query(limit: limit), .limit("output")) }
        for baseline in [-1.0001, 1.0001] { refuses([], query(baseline: baseline), .invalidBounds) }
        for weight in [-1.0, 100.0001] {
            refuses([], query(weight: weight), .invalidBounds)
            refuses([record(weight: weight)], query(), .invalidBounds)
        }
        for base in [-1.0, 1_000_001] { refuses([record(base: base)], query(), .invalidBounds) }
    }

    func testIdentityAndIDByteLimits() throws {
        refuses([record(), record()], query(), .duplicateID)
        for id in ["", "a\n", "a\u{7f}", "a\u{85}"] { refuses([record(id)], query(), .invalidID) }
        XCTAssertEqual(try EmbeddingRecall.select([record(String(repeating: "é", count: 64))], query: query()).count, 1)
        refuses([record(String(repeating: "é", count: 64) + "x")], query(), .limit("id"))
        // Canonically equivalent strings remain distinct recorded IDs.
        XCTAssertEqual(try EmbeddingRecall.select([record("é"), record("e\u{301}")], query: query()).count, 2)
    }

    func testExactAndOverRecordDimensionAndTotalComponentLimits() throws {
        let records = (0..<2048).map { record("\($0)", [1]) }
        XCTAssertEqual(try EmbeddingRecall.select(records, query: query([1])).count, 8)
        refuses(records + [record("extra", [1])], query([1]), .limit("records"))
        let vector = Array(repeating: 1.0, count: 4096)
        // 255 records + query = exactly 1,048,576 components.
        let full = (0..<255).map { record("\($0)", vector, base: 1_000_000, weight: 100) }
        let hits = try EmbeddingRecall.select(full, query: query(vector, baseline: -1, weight: 100))
        XCTAssertEqual(hits.count, 8)
        XCTAssertEqual(hits[0].score, 100_020_000)
        refuses(full + [record("extra", vector)], query(vector), .limit("components"))
        XCTAssertEqual(try EmbeddingRecall.select([], query: query(vector)), [])
    }

    func testHugeTinyAndMixedFiniteVectorsDoNotOverflowOrUnderflow() throws {
        for magnitude in [Double.greatestFiniteMagnitude, Double.leastNonzeroMagnitude, 1.0] {
            let hits = try EmbeddingRecall.select([record("same", [magnitude, magnitude]),
                                                   record("opposite", [-magnitude, -magnitude])],
                                                  query: query([magnitude, magnitude]))
            XCTAssertEqual(hits.map(\.id), ["same"])
            XCTAssertEqual(hits[0].score, 1, accuracy: 1e-14)
            XCTAssertTrue(hits[0].similarity.isFinite)
        }
        let mixed = [Double.greatestFiniteMagnitude, Double.leastNonzeroMagnitude]
        XCTAssertEqual(try EmbeddingRecall.select([record("mixed", mixed)], query: query(mixed))[0].score, 1)
    }

    func testRecordedOfflineReplayHasIdenticalSerializedDigestAndPreservesInputs() throws {
        // The retained event contains vectors, not a callable adapter. This test
        // has no Session, provider, transport or environment dependency to use.
        let records = [record("beta", [3, 4], base: 1), record("alpha", [1, 0]), record("none", [-1, 0])]
        let q = query(baseline: 0.25, weight: 2)
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys]
        let before = try encoder.encode(records), queryBefore = try encoder.encode(q)
        let first = try encoder.encode(EmbeddingRecall.select(records, query: q))
        let restored = try JSONDecoder().decode([EmbeddingRecallRecord].self, from: before)
        let restoredQuery = try JSONDecoder().decode(EmbeddingRecallQuery.self, from: queryBefore)
        func digest(_ data: Data) -> UInt64 {
            // FNV-1a replay checksum, not a security or authority primitive.
            data.reduce(0xcbf29ce484222325) { ($0 ^ UInt64($1)) &* 0x100000001b3 }
        }
        for _ in 0..<10 {
            let replay = try encoder.encode(EmbeddingRecall.select(restored.reversed(), query: restoredQuery))
            XCTAssertEqual(first, replay)
            XCTAssertEqual(digest(first), digest(replay))
        }
        XCTAssertEqual(try encoder.encode(records), before)
        XCTAssertEqual(try encoder.encode(q), queryBefore)
        let invalid = [record("a"), record("a")], invalidBefore = try encoder.encode([record("a"), record("a")])
        refuses(invalid, q, .duplicateID)
        XCTAssertEqual(try encoder.encode(invalid), invalidBefore)
    }
}
