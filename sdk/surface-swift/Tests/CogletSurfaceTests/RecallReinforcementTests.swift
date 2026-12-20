import Foundation
import XCTest
@testable import CogletSurface

final class RecallReinforcementTests: XCTestCase {
    private let day = RecallReinforcement.dayMS

    private func episode(pinned: Bool = false) throws -> RecallReinforcementBatch {
        try RecallReinforcement.initialize(.init(), id: "ep", text: "weekly owner review",
                                          kind: .episode, pinned: pinned, nowMS: 0)
    }

    func testEpisodeFactInitialization() throws {
        let empty = RecallReinforcementBatch()
        let ep = try episode()
        XCTAssertEqual(ep.records[0].stabilityMS, day)
        XCTAssertEqual(ep.records[0].uses, 0)
        XCTAssertEqual(empty.records, [])
        let fact = try RecallReinforcement.initialize(ep, id: "fact", text: "owner promise",
                                                     kind: .fact, weightPermille: 2500, nowMS: day)
        XCTAssertEqual(fact.records[1].stabilityMS, 10 * day)
        XCTAssertEqual(fact.records[1].createdMS, day)
        XCTAssertEqual(fact.records[1].lastUsedMS, day)
        XCTAssertEqual(ep.records.count, 1)
        let tiny = try RecallReinforcement.initialize(.init(), id: "tiny", text: "x", kind: .episode,
                                                     weightPermille: 1, nowMS: 0)
        XCTAssertEqual(tiny.records[0].stabilityMS, day / 1000)
        let heavy = try RecallReinforcement.initialize(.init(), id: "heavy", text: "x", kind: .fact,
                                                      weightPermille: 100_000, nowMS: .max)
        XCTAssertEqual(heavy.records[0].stabilityMS, 400 * day)
        XCTAssertEqual(heavy.logicalTimeMS, .max)
        for weight: UInt32 in [0, 100_001, .max] {
            XCTAssertThrowsError(try RecallReinforcement.initialize(empty, id: "x", text: "x",
                                    kind: .episode, weightPermille: weight, nowMS: 0))
        }
    }

    func testRustGrowthVectors() throws {
        let ep = try episode()
        let vectors: [(UInt64, UInt64, UInt64)] = [
            (0, 1_000_000, 86_400_000),
            (day, 900_000, 216_000_000),
            (10 * day, 546_711, 673_862_544)
        ]
        for (time, chance, stability) in vectors {
            XCTAssertEqual(RecallSelection.chancePPM(elapsedMS: time, stabilityMS: day), chance)
            let next = try RecallReinforcement.touch(ep, ids: ["ep"], nowMS: time)
            XCTAssertEqual(next.records[0].stabilityMS, stability)
            XCTAssertEqual(next.records[0].lastUsedMS, time)
            XCTAssertEqual(next.records[0].uses, 1)
        }
        let frozen = try RecallReinforcement.touch(ep, ids: ["ep"], nowMS: .max, forgetfulnessPermille: 0)
        XCTAssertEqual(frozen.records[0].stabilityMS, day)
        let saturatedElapsed = try RecallReinforcement.touch(ep, ids: ["ep"], nowMS: .max,
                                                            forgetfulnessPermille: 1_000_000)
        let chance = RecallSelection.chancePPM(elapsedMS: .max, stabilityMS: day)
        XCTAssertEqual(saturatedElapsed.records[0].stabilityMS, day * (1_000_000 + 15 * (1_000_000 - chance)) / 1_000_000)
    }

    func testWeeklyReuse() throws {
        var state = try episode()
        for week in 1...8 {
            state = try RecallReinforcement.touch(state, ids: ["ep"], nowMS: UInt64(week) * 7 * day)
        }
        XCTAssertEqual(state.records[0].uses, 8)
        XCTAssertGreaterThan(RecallSelection.chancePPM(elapsedMS: 90 * day,
                                                      stabilityMS: state.records[0].stabilityMS), 750_000)
    }

    func testPinnedAndSaturation() throws {
        let pinned = try episode(pinned: true)
        let touched = try RecallReinforcement.touch(pinned, ids: ["ep"], nowMS: .max)
        XCTAssertEqual(touched.records[0].stabilityMS, day)
        XCTAssertEqual(touched.records[0].uses, 1)
        XCTAssertEqual(touched.records[0].lastUsedMS, .max)
        let full = ReinforcedRecallRecord(id: "full", text: "x", kind: .fact,
            createdMS: 0, lastUsedMS: 0, stabilityMS: RecallReinforcement.maximumStabilityMS, uses: .max)
        let next = try RecallReinforcement.touch(.init(records: [full]), ids: ["full"], nowMS: .max)
        XCTAssertEqual(next.records[0].stabilityMS, RecallReinforcement.maximumStabilityMS)
        XCTAssertEqual(next.records[0].uses, .max)
        let sameTime = try RecallReinforcement.touch(touched, ids: ["ep"], nowMS: .max)
        XCTAssertEqual(sameTime.records[0].uses, 2)
    }

    func testBatchRefusalIsAtomic() throws {
        let ep = try episode()
        let state = try RecallReinforcement.initialize(ep, id: "other", text: "unrelated", kind: .fact, nowMS: day)
        let snapshot = try JSONEncoder().encode(state)
        for ids in [["ep", "missing"], ["ep", "ep"], [""], ["\n"], [String(repeating: "x", count: 129)],
                    Array(repeating: "ep", count: 2049)] {
            XCTAssertThrowsError(try RecallReinforcement.touch(state, ids: ids, nowMS: 2 * day))
            XCTAssertEqual(try JSONEncoder().encode(state).count, snapshot.count)
            XCTAssertEqual(state, try JSONDecoder().decode(RecallReinforcementBatch.self, from: snapshot))
        }
        XCTAssertThrowsError(try RecallReinforcement.touch(state, ids: [], nowMS: 0))
        XCTAssertThrowsError(try RecallReinforcement.touch(state, ids: [], nowMS: day, forgetfulnessPermille: 1_000_001))
        XCTAssertThrowsError(try RecallReinforcement.initialize(state, id: "ep", text: "x", kind: .fact, nowMS: day))
        XCTAssertThrowsError(try RecallReinforcement.initialize(state, id: "new", text: "x", kind: .fact, nowMS: 0))
        let badStates = [
            ReinforcedRecallRecord(id: "bad", text: "x", kind: .fact, createdMS: 1, lastUsedMS: 0, stabilityMS: day),
            ReinforcedRecallRecord(id: "bad", text: "x", kind: .fact, createdMS: 0, lastUsedMS: 2 * day, stabilityMS: day),
            ReinforcedRecallRecord(id: "bad", text: "x", kind: .fact, createdMS: 0, lastUsedMS: 0, stabilityMS: 0),
            ReinforcedRecallRecord(id: "bad", text: "x", kind: .fact, createdMS: 0, lastUsedMS: 0, stabilityMS: .max),
            ReinforcedRecallRecord(id: "bad", text: "", kind: .fact, createdMS: 0, lastUsedMS: 0, stabilityMS: day),
            ReinforcedRecallRecord(id: "bad", text: "x", tags: ["1 2 3 4 5 6 7 8 9"], kind: .fact,
                                  createdMS: 0, lastUsedMS: 0, stabilityMS: day),
            ReinforcedRecallRecord(id: "bad", text: "x", kind: .fact, weightPermille: 0,
                                  pinned: true, createdMS: 0, lastUsedMS: 0, stabilityMS: day)
        ]
        for bad in badStates {
            let batch = RecallReinforcementBatch(records: state.records + [bad], logicalTimeMS: day)
            XCTAssertThrowsError(try RecallReinforcement.touch(batch, ids: ["ep"], nowMS: 3 * day))
            XCTAssertThrowsError(try RecallReinforcement.touch(batch, ids: [], nowMS: 3 * day))
            XCTAssertThrowsError(try RecallReinforcement.initialize(batch, id: "new", text: "x", kind: .fact, nowMS: 3 * day))
            XCTAssertEqual(batch.records.last, bad)
        }
        let duplicates = RecallReinforcementBatch(records: [state.records[0], state.records[0]], logicalTimeMS: day)
        XCTAssertThrowsError(try RecallReinforcement.touch(duplicates, ids: [], nowMS: day))
        let over = RecallReinforcementBatch(records: Array(repeating: state.records[0], count: 2049), logicalTimeMS: day)
        XCTAssertThrowsError(try RecallReinforcement.touch(over, ids: [], nowMS: day))
        let advanced = try RecallReinforcement.touch(state, ids: [], nowMS: 2 * day)
        XCTAssertEqual(advanced.records, state.records)
        XCTAssertEqual(advanced.logicalTimeMS, 2 * day)
        XCTAssertThrowsError(try RecallReinforcement.touch(advanced, ids: [], nowMS: day))
        let used = try RecallReinforcement.touch(state, ids: ["ep"], nowMS: 2 * day)
        XCTAssertEqual(used.records[1], state.records[1])
    }

    func testInclusiveBoundsAndRawIDs() throws {
        let rows = (0..<2048).map { i in
            ReinforcedRecallRecord(id: "r\(i)", text: String(repeating: "x", count: 2048),
                kind: .episode, createdMS: 0, lastUsedMS: 0, stabilityMS: day)
        }
        let batch = RecallReinforcementBatch(records: rows)
        let all = try RecallReinforcement.touch(batch, ids: rows.map(\.id), nowMS: day)
        XCTAssertEqual(all.records.count, 2048)
        XCTAssertTrue(all.records.allSatisfy { $0.uses == 1 && $0.stabilityMS == 216_000_000 })
        XCTAssertThrowsError(try RecallReinforcement.initialize(batch, id: "extra", text: "x", kind: .fact, nowMS: day))
        let raw = try RecallReinforcement.initialize(.init(), id: "é", text: "x", kind: .episode, nowMS: 0)
        let distinct = try RecallReinforcement.initialize(raw, id: "e\u{301}", text: "x", kind: .fact, nowMS: 0)
        let touched = try RecallReinforcement.touch(distinct, ids: ["e\u{301}"], nowMS: day)
        XCTAssertEqual(touched.records[0].uses, 0)
        XCTAssertEqual(touched.records[1].uses, 1)
        for (id, text, tags) in [
            ("", "x", [String]()), ("bad\n", "x", []), (String(repeating: "i", count: 129), "x", []),
            ("id", "", []), ("id", String(repeating: "x", count: 2049), []),
            ("id", "x", Array(repeating: "a", count: 9)), ("id", "x", [String(repeating: "a", count: 129)])
        ] {
            XCTAssertThrowsError(try RecallReinforcement.initialize(.init(), id: id, text: text, tags: tags,
                                                                   kind: .episode, nowMS: 0))
        }
    }

    func testOfflineSelectionReplay() throws {
        let state = try episode()
        let bytes = try JSONEncoder().encode(state)
        let ids = try JSONEncoder().encode(["ep"])
        let time = try JSONEncoder().encode(10 * day)
        func replay() throws -> RecallReinforcementBatch {
            let restored = try JSONDecoder().decode(RecallReinforcementBatch.self, from: bytes)
            let hits = try RecallSelection.select(restored.records.map(\.selectionRecord), query:
                RecallQuery(text: "owner", nowMS: 0, seed: 42))
            XCTAssertEqual(hits.count, 1)
            XCTAssertEqual(restored.records[0].uses, 0)
            return try RecallReinforcement.touch(restored,
                ids: JSONDecoder().decode([String].self, from: ids),
                nowMS: JSONDecoder().decode(UInt64.self, from: time))
        }
        let first = try replay()
        XCTAssertEqual(first, try replay())
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys]
        XCTAssertEqual(try encoder.encode(first), try encoder.encode(replay()))
        XCTAssertEqual(state.records[0].uses, 0)
    }
}
