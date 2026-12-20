import XCTest
import CogletSurface

final class LastSeenTests: XCTestCase {
    func testExecutableUsage() throws {
        var seen = LastSeenTable()
        XCTAssertNil(try seen.observe(reader: "alice", entity: "chest", state: "full", sequence: 0))
        let change = try XCTUnwrap(seen.observe(reader: "alice", entity: "chest", state: "empty", sequence: 1))
        XCTAssertEqual(change.reader, "alice")
        XCTAssertEqual(change.entity, "chest")
        XCTAssertEqual(change.was, "full")
        XCTAssertEqual(change.now, "empty")
        XCTAssertEqual(change.sequence, 1)
        XCTAssertNil(try seen.observe(reader: "alice", entity: "chest", state: "empty", sequence: 2))
    }

    func testTwoReadersIsolated() throws {
        var seen = LastSeenTable()
        try seen.observe(reader: "a", entity: "chest", state: "full", sequence: 1)
        try seen.observe(reader: "b", entity: "chest", state: "empty", sequence: 2)
        XCTAssertNil(try seen.observe(reader: "b", entity: "chest", state: "empty", sequence: 3))
        XCTAssertEqual(try seen.observe(reader: "a", entity: "chest", state: "empty", sequence: 4)?.was, "full")
        try seen.observe(reader: "a", entity: "chest", state: nil, sequence: 5)
        XCTAssertEqual(seen.count, 1)
        XCTAssertNil(try seen.observe(reader: "b", entity: "chest", state: "empty", sequence: 6))
        XCTAssertEqual(try seen.observe(reader: "b", entity: "chest", state: "full", sequence: 7)?.was, "empty")
    }

    func testChangesAndDisappearanceOnce() throws {
        var seen = LastSeenTable()
        XCTAssertNil(try seen.observe(reader: "r", entity: "e", state: nil, sequence: 0))
        XCTAssertEqual(seen.count, 0)
        XCTAssertNil(try seen.observe(reader: "r", entity: "e", state: "", sequence: 1))
        XCTAssertNil(try seen.observe(reader: "r", entity: "e", state: "", sequence: 2))
        XCTAssertEqual(try seen.observe(reader: "r", entity: "e", state: "new", sequence: 3)?.was, "")
        XCTAssertNil(try seen.observe(reader: "r", entity: "e", state: "new", sequence: 4))
        let gone = try XCTUnwrap(seen.observe(reader: "r", entity: "e", state: nil, sequence: 5))
        XCTAssertEqual(gone.was, "new")
        XCTAssertNil(gone.now)
        XCTAssertEqual(seen.count, 0)
        XCTAssertNil(try seen.observe(reader: "r", entity: "e", state: nil, sequence: 6))
        // Reappearance (even with a different state) starts a fresh baseline.
        XCTAssertNil(try seen.observe(reader: "r", entity: "e", state: "back", sequence: 7))
        XCTAssertNil(try seen.observe(reader: "r", entity: "e", state: "back", sequence: 8))
        XCTAssertEqual(try seen.observe(reader: "r", entity: "e", state: "again", sequence: 9)?.was, "back")
    }

    func testDeterministicReplay() throws {
        let observations: [(String, String, String?)] = [
            ("b", "z", "one"), ("a", "z", "one"), ("b", "a", "two"),
            ("a", "z", "two"), ("b", "z", nil), ("b", "z", nil),
            ("b", "z", "back"), ("b", "z", ""), ("b", "a", "two")
        ]
        func replay() throws -> ([LastSeenChange], [LastSeenTable]) {
            var table = LastSeenTable()
            var changes: [LastSeenChange] = []
            var states: [LastSeenTable] = []
            for (sequence, observation) in observations.enumerated() {
                if let change = try table.observe(reader: observation.0, entity: observation.1,
                                                  state: observation.2, sequence: UInt64(sequence)) {
                    changes.append(change)
                }
                states.append(table)
            }
            return (changes, states)
        }
        let expected = try replay()
        XCTAssertEqual(expected.0.count, 3)
        for _ in 0..<10 {
            let actual = try replay()
            XCTAssertEqual(actual.0, expected.0)
            XCTAssertEqual(actual.1, expected.1)
            XCTAssertEqual(actual.1.map(\.entries), expected.1.map(\.entries))
        }
        XCTAssertEqual(expected.1.last?.entries.map { ($0.reader + "/" + $0.entity) }, ["a/z", "b/a", "b/z"])
    }

    private func refuses(_ table: inout LastSeenTable, _ error: LastSeenError,
                         reader: String = "r", entity: String = "e", state: String? = "x",
                         sequence: UInt64 = 100, file: StaticString = #filePath, line: UInt = #line) {
        let before = table
        XCTAssertThrowsError(try table.observe(reader: reader, entity: entity, state: state, sequence: sequence),
                             file: file, line: line) {
            XCTAssertEqual($0 as? LastSeenError, error, file: file, line: line)
        }
        XCTAssertEqual(table, before, file: file, line: line)
        XCTAssertEqual(table.entries, before.entries, file: file, line: line)
    }

    func testLimitsRefuseAtomically() throws {
        var table = LastSeenTable()
        refuses(&table, .invalidReader, reader: "")
        refuses(&table, .invalidEntity, entity: "")
        for id in [String(repeating: "a", count: 129), String(repeating: "é", count: 65)] {
            refuses(&table, .invalidReader, reader: id)
            refuses(&table, .invalidEntity, entity: id)
        }
        let exactID = String(repeating: "é", count: 64)
        let exactState = String(repeating: "é", count: 1024)
        XCTAssertNil(try table.observe(reader: exactID, entity: exactID, state: exactState, sequence: 0))
        for state in [String(repeating: "a", count: 2049), String(repeating: "é", count: 1025)] {
            refuses(&table, .stateTooLarge, reader: exactID, entity: exactID, state: state)
        }
        for n in 1..<LastSeenTable.maximumEntries {
            try table.observe(reader: "r", entity: String(n), state: "", sequence: UInt64(n))
        }
        XCTAssertEqual(table.count, 4096)
        refuses(&table, .capacityExceeded, sequence: 4096)
        // A refused high sequence must not prevent this lower successful update.
        refuses(&table, .capacityExceeded, reader: "new", sequence: UInt64.max)
        XCTAssertEqual(try table.observe(reader: exactID, entity: exactID, state: "changed", sequence: 4096)?.was, exactState)
        try table.observe(reader: exactID, entity: exactID, state: nil, sequence: 4097)
        XCTAssertEqual(table.count, 4095)
        XCTAssertNil(try table.observe(reader: "new", entity: "e", state: "ok", sequence: 4098))
        XCTAssertEqual(table.count, 4096)
        // Unknown absence never allocates a tombstone, including at capacity.
        XCTAssertNil(try table.observe(reader: "unknown", entity: "e", state: nil, sequence: 4099))
        XCTAssertEqual(table.count, 4096)
        refuses(&table, .staleSequence, sequence: 4099)
        refuses(&table, .staleSequence, sequence: 0)
    }

    func testStaleSequencesAndTerminalSequence() throws {
        var table = LastSeenTable()
        try table.observe(reader: "r", entity: "e", state: "first", sequence: 10)
        refuses(&table, .staleSequence, state: "changed", sequence: 10)
        refuses(&table, .staleSequence, reader: "other", sequence: 9)
        try table.observe(reader: "r", entity: "e", state: nil, sequence: 11)
        refuses(&table, .staleSequence, state: "resurrect", sequence: 10)
        XCTAssertNil(try table.observe(reader: "unknown", entity: "e", state: nil, sequence: UInt64.max))
        refuses(&table, .staleSequence, sequence: UInt64.max)
        refuses(&table, .staleSequence, sequence: 0)
    }

    func testByteExactUnicodeAndValueOwnership() throws {
        let composed = "\u{e9}"
        let decomposed = "e\u{301}"
        XCTAssertEqual(composed, decomposed) // Swift String equality is not byte equality.
        var table = LastSeenTable()
        try table.observe(reader: composed, entity: composed, state: composed, sequence: 0)
        XCTAssertNil(try table.observe(reader: decomposed, entity: composed, state: "different reader", sequence: 1))
        XCTAssertNil(try table.observe(reader: composed, entity: decomposed, state: "different entity", sequence: 2))
        XCTAssertEqual(table.count, 3)
        let original = table
        var copy = table
        let change = try XCTUnwrap(copy.observe(reader: composed, entity: composed, state: decomposed, sequence: 3))
        XCTAssertTrue(change.was.utf8.elementsEqual(composed.utf8))
        XCTAssertTrue(change.now!.utf8.elementsEqual(decomposed.utf8))
        XCTAssertNotEqual(copy, original)
        XCTAssertEqual(table, original)
        XCTAssertNil(try copy.observe(reader: composed, entity: composed, state: decomposed, sequence: 4))
        // Decomposed identity is byte-ordered before composed identity.
        XCTAssertTrue(table.entries.first!.reader.utf8.elementsEqual(decomposed.utf8))
    }
}
