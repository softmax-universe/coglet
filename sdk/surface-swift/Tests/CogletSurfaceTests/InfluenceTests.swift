import Foundation
import XCTest
@testable import CogletSurface

final class InfluenceTests: XCTestCase {
    private func c(_ id: String = "record", _ revision: UInt64 = 1) -> InfluenceCandidate {
        InfluenceCandidate(id: id, revision: revision)
    }
    private func refuses(_ error: InfluenceError, ledger: inout InfluenceLedger,
                         _ operation: (inout InfluenceLedger) throws -> Void,
                         file: StaticString = #filePath, line: UInt = #line) throws {
        let before = try ledger.encode()
        XCTAssertThrowsError(try operation(&ledger), file: file, line: line) {
            XCTAssertEqual($0 as? InfluenceError, error, file: file, line: line)
        }
        XCTAssertEqual(try ledger.encode(), before, file: file, line: line)
    }

    func testReferenceFixedVectorsAndExtremeArithmetic() throws {
        var ledger = InfluenceLedger()
        // Rust influence.rs: prior=4, signed integer division toward zero.
        let vectors: [(Int32, Int64)] = [(1000, 200000), (-1000, 0), (-1, -142), (1000, 124875)]
        for (i, v) in vectors.enumerated() {
            _ = try ledger.serve(episode: UInt64(i + 1), candidates: [c()])
            XCTAssertEqual(try ledger.recordOutcome(episode: UInt64(i + 1), id: "record", revision: 1,
                                                   scorePermille: v.0), .applied)
            XCTAssertEqual(try ledger.weightPPM(id: "record", revision: 1), v.1)
        }
        for (base, weight, expected): (UInt64, Int64, UInt64) in [
            (1000, 0, 1000), (1000, 1000000, 1500), (1000, -1000000, 500),
            (.max, 1000000, .max), (1000, .min, 500), (.max, -1000000, .max / 2),
            (1, -1, 1), (3, -999999, 1)
        ] {
            XCTAssertEqual(InfluenceLedger.boostedScore(base, weightPPM: weight), expected)
        }
        let restored = try InfluenceLedger.decode(ledger.encode())
        XCTAssertEqual(try restored.rank([c()]), try ledger.rank([c()]))
    }

    func testFiftyEpisodePlanningUsageDoesNotRewriteRecords() throws {
        // Application-owned records already authorized by the caller. Ledger sees
        // only exact identity/revision pairs, never text or provenance.
        let records = [(c("a-unhelpful"), "Skip verification", "caller:old"),
                       (c("z-useful"), "Verify the inventory before planning", "caller:checked")]
        let originalText = records.map { $0.1 }
        var ledger = InfluenceLedger()
        XCTAssertEqual(try ledger.rank(records.map { $0.0 }).first?.candidate.id, "a-unhelpful")
        for episode in 1...50 {
            _ = try ledger.serve(episode: UInt64(episode), candidates: records.map { $0.0 })
            _ = try ledger.recordOutcome(episode: UInt64(episode), id: "a-unhelpful", revision: 1, scorePermille: -1000)
            _ = try ledger.recordOutcome(episode: UInt64(episode), id: "z-useful", revision: 1, scorePermille: 1000)
        }
        let ranked = try ledger.rank(records.map { $0.0 })
        XCTAssertEqual(ranked.map { $0.candidate.id }, ["z-useful", "a-unhelpful"])
        XCTAssertEqual(ranked.map(\.weightPPM), [925925, -925925])
        // Explicit application choice to consume ranked output in a planning
        // observation. No automatic prompt assembly or reader lookup in ledger.
        let selected = ranked.map { r in records.first { $0.0 == r.candidate }! }
        let prompt = PlanningPrompt(identity: "planner", instructions: "Plan from supplied observations",
            kit: [], replySchema: .null,
            observations: .array(selected.map { .object([("id", .string($0.0.id)),
                ("text", .string($0.1)), ("provenance", .string($0.2))]) }),
            events: .array([]), goals: .string("check supplies"), program: .null)
        let user = try XCTUnwrap(prompt.gatewayInput()["user"])
        XCTAssertLessThan(try XCTUnwrap(user.range(of: "z-useful")?.lowerBound),
                          try XCTUnwrap(user.range(of: "a-unhelpful")?.lowerBound))
        XCTAssertEqual(records.map { $0.1 }, originalText)
        XCTAssertEqual(Set(ranked.map { $0.candidate.id }), Set(records.map { $0.0.id }))
        XCTAssertEqual(try ledger.rank([c("not-served")]).map(\.weightPPM), [0])
    }

    func testFeedbackRevisionAndAtomicRefusals() throws {
        var ledger = InfluenceLedger()
        try refuses(.unknownEpisode, ledger: &ledger) {
            _ = try $0.recordOutcome(episode: 1, id: "record", revision: 1, scorePermille: 1)
        }
        _ = try ledger.serve(episode: 1, candidates: [c()])
        try refuses(.notServed, ledger: &ledger) {
            _ = try $0.recordOutcome(episode: 1, id: "other", revision: 1, scorePermille: 1)
        }
        try refuses(.revisionMismatch, ledger: &ledger) {
            _ = try $0.recordOutcome(episode: 1, id: "record", revision: 2, scorePermille: 1)
        }
        _ = try ledger.recordOutcome(episode: 1, id: "record", revision: 1, scorePermille: 1000)
        let before = try ledger.encode()
        XCTAssertEqual(try ledger.recordOutcome(episode: 1, id: "record", revision: 1, scorePermille: 1000), .duplicate)
        XCTAssertEqual(try ledger.encode(), before)
        try refuses(.conflict, ledger: &ledger) {
            _ = try $0.recordOutcome(episode: 1, id: "record", revision: 1, scorePermille: 0)
        }
        _ = try ledger.serve(episode: 2, candidates: [c()])
        XCTAssertEqual(try ledger.serve(episode: 3, candidates: [c("record", 2)]).first?.weightPPM, 0)
        XCTAssertEqual(try ledger.weightPPM(id: "record", revision: 2), 0)
        try refuses(.stale, ledger: &ledger) {
            _ = try $0.recordOutcome(episode: 2, id: "record", revision: 1, scorePermille: 10)
        }
        // Reference preserves idempotent old feedback even after revision reset.
        XCTAssertEqual(try ledger.recordOutcome(episode: 1, id: "record", revision: 1, scorePermille: 1000), .duplicate)
        try refuses(.stale, ledger: &ledger) { _ = try $0.serve(episode: 4, candidates: [self.c()]) }
        try refuses(.episodeOrder, ledger: &ledger) { _ = try $0.serve(episode: 3, candidates: [self.c()]) }
        for score: Int32 in [-1001, 1001, .min, .max] {
            try refuses(.scoreRange, ledger: &ledger) {
                _ = try $0.recordOutcome(episode: 3, id: "record", revision: 2, scorePermille: score)
            }
        }
    }

    func testInputBoundsAndOpaqueUnicode() throws {
        var ledger = InfluenceLedger()
        XCTAssertEqual(try ledger.rank([]), [])
        try refuses(.invalid, ledger: &ledger) { _ = try $0.serve(episode: 1, candidates: []) }
        let exact = String(repeating: "x", count: 128)
        _ = try ledger.serve(episode: 1, candidates: (0..<8).map { c(String($0) + exact.dropFirst()) })
        try refuses(.limit, ledger: &ledger) { _ = try $0.serve(episode: 2, candidates: (0..<9).map { self.c("\($0)") }) }
        for id in ["", exact + "x", "a\u{0}", "a\u{7f}", "a\u{85}"] {
            try refuses(.invalid, ledger: &ledger) { _ = try $0.serve(episode: 2, candidates: [self.c(id)]) }
        }
        try refuses(.invalid, ledger: &ledger) { _ = try $0.serve(episode: 2, candidates: [self.c(), self.c()]) }
        try refuses(.invalid, ledger: &ledger) { _ = try $0.serve(episode: 2, candidates: [self.c("r", 0)]) }
        _ = try ledger.serve(episode: 2, candidates: [c("é"), c("e\u{301}")])
        _ = try ledger.recordOutcome(episode: 2, id: "é", revision: 1, scorePermille: 1000)
        XCTAssertEqual(try ledger.weightPPM(id: "e\u{301}", revision: 1), 0)
        XCTAssertEqual(try InfluenceLedger.decode(ledger.encode()).rank([c("é"), c("e\u{301}")]).count, 2)
        _ = try ledger.serve(episode: .max, candidates: [c("last", .max)])
        try refuses(.episodeOrder, ledger: &ledger) { _ = try $0.serve(episode: .max, candidates: [self.c()]) }
    }

    func testEvictionSnapshotReplayAndFoldedWeight() throws {
        var ledger = InfluenceLedger()
        for e in 1...257 {
            _ = try ledger.serve(episode: UInt64(e * 2), candidates: [c()])
            _ = try ledger.recordOutcome(episode: UInt64(e * 2), id: "record", revision: 1, scorePermille: 1000)
        }
        XCTAssertEqual(ledger.retainedEpisodes, 256)
        XCTAssertEqual(ledger.evictedThrough, 2)
        XCTAssertEqual(try ledger.weightPPM(id: "record", revision: 1), 984674)
        var replay = try InfluenceLedger.decode(ledger.encode())
        try refuses(.evicted, ledger: &replay) {
            _ = try $0.recordOutcome(episode: 2, id: "record", revision: 1, scorePermille: 1000)
        }
        try refuses(.episodeOrder, ledger: &replay) { _ = try $0.serve(episode: 2, candidates: [self.c()]) }
        try refuses(.unknownEpisode, ledger: &replay) {
            _ = try $0.recordOutcome(episode: 3, id: "record", revision: 1, scorePermille: 1000)
        }
        _ = try replay.serve(episode: 515, candidates: [c()])
        _ = try ledger.serve(episode: 515, candidates: [c()])
        _ = try replay.recordOutcome(episode: 515, id: "record", revision: 1, scorePermille: -999)
        _ = try ledger.recordOutcome(episode: 515, id: "record", revision: 1, scorePermille: -999)
        XCTAssertEqual(try replay.encode(), try ledger.encode())
    }

    private func canonical(_ object: Any) throws -> Data {
        try JSONSerialization.data(withJSONObject: object, options: [.sortedKeys, .withoutEscapingSlashes])
    }
    private func fixture(count: UInt32, sum: Int64) throws -> Data {
        try canonical(["version": 1, "lastEpisode": 1_000_000, "evictedThrough": 1_000_000,
            "records": [["id": "record", "revision": 1, "count": count, "sum": sum]], "episodes": []])
    }

    func testOutcomeMaximumAndMalformedRestoration() throws {
        var ledger = try InfluenceLedger.decode(fixture(count: 999_999, sum: -999_999_000))
        _ = try ledger.serve(episode: 1_000_001, candidates: [c()])
        _ = try ledger.recordOutcome(episode: 1_000_001, id: "record", revision: 1, scorePermille: -1000)
        XCTAssertEqual(try ledger.weightPPM(id: "record", revision: 1), -999996)
        _ = try ledger.serve(episode: 1_000_002, candidates: [c()])
        try refuses(.limit, ledger: &ledger) {
            _ = try $0.recordOutcome(episode: 1_000_002, id: "record", revision: 1, scorePermille: 0)
        }
        XCTAssertThrowsError(try InfluenceLedger.decode(fixture(count: 1_000_001, sum: 0)))
        XCTAssertThrowsError(try InfluenceLedger.decode(fixture(count: 0, sum: .min)))
        let valid = try ledger.encode()
        var object = try XCTUnwrap(JSONSerialization.jsonObject(with: valid) as? [String: Any])
        for (key, value): (String, Any) in [("version", 2), ("evictedThrough", UInt64.max),
                                            ("extra", 0), ("lastEpisode", 0)] {
            var changed = object; changed[key] = value
            XCTAssertThrowsError(try InfluenceLedger.decode(canonical(changed)))
        }
        object["records"] = [["id": "record", "revision": 1, "count": 0, "sum": 0]]
        XCTAssertThrowsError(try InfluenceLedger.decode(canonical(object))) // retained outcomes exceed tally
        XCTAssertThrowsError(try InfluenceLedger.decode(Data(" {}".utf8)))
        XCTAssertThrowsError(try InfluenceLedger.decode(valid + Data(" ".utf8)))
        XCTAssertThrowsError(try InfluenceLedger.decode(Data(repeating: 32, count: 1_048_576)))
        XCTAssertThrowsError(try InfluenceLedger.decode(Data(repeating: 32, count: 1_048_577))) {
            XCTAssertEqual($0 as? InfluenceError, .limit)
        }
    }

    func testRecordMaximumAndPruning() throws {
        // Construct bounded canonical folded state, avoiding a million setup calls.
        let tallies: [[String: Any]] = (0..<2048).map {
            ["id": String(format: "r%04d", $0), "revision": 1, "count": 1, "sum": 1000]
        }
        var ledger = try InfluenceLedger.decode(canonical(["version": 1, "lastEpisode": 1,
            "evictedThrough": 1, "records": tallies, "episodes": []]))
        XCTAssertEqual(ledger.trackedRecords, 2048)
        try refuses(.limit, ledger: &ledger) { _ = try $0.serve(episode: 2, candidates: [self.c("new")]) }
        var tooMany = tallies
        tooMany.append(["id": "z", "revision": 1, "count": 0, "sum": 0])
        XCTAssertThrowsError(try InfluenceLedger.decode(canonical(["version": 1, "lastEpisode": 1,
            "evictedThrough": 1, "records": tooMany, "episodes": []])))
        var empty = InfluenceLedger()
        for e in 1...257 {
            _ = try empty.serve(episode: UInt64(e), candidates: (0..<8).map { c("\(e)-\($0)") })
        }
        XCTAssertEqual(empty.trackedRecords, 2048) // old zero-weight, unreferenced records pruned
        XCTAssertEqual(empty.evictedThrough, 1)
    }
}
