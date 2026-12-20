import XCTest
import CogletSurface

final class LastSeenBatchTests: XCTestCase {
    private func o(_ entity: String, _ state: String?, _ sequence: UInt64) -> LastSeenObservation {
        o("r", entity, state, sequence)
    }

    private func o(_ reader: String, _ entity: String, _ state: String?, _ sequence: UInt64)
        -> LastSeenObservation {
        LastSeenObservation(reader: reader, entity: entity, state: state, sequence: sequence)
    }

    private func refuses(_ table: inout LastSeenTable, _ inputs: [LastSeenObservation],
                         _ error: LastSeenError, limits: LastSeenOutputLimits = .init(),
                         file: StaticString = #filePath, line: UInt = #line) {
        let before = table
        XCTAssertThrowsError(try table.observeBatch(inputs, limits: limits), file: file, line: line) {
            XCTAssertEqual($0 as? LastSeenError, error, file: file, line: line)
        }
        XCTAssertEqual(table, before, file: file, line: line)
        XCTAssertEqual(table.entries, before.entries, file: file, line: line)
        XCTAssertEqual(table.lastSequence, before.lastSequence, file: file, line: line)
    }

    func test_batch_matches_sequential() throws {
        var batch = LastSeenTable()
        XCTAssertEqual(try batch.observeBatch([]), [])
        XCTAssertNil(batch.lastSequence)
        try batch.observeBatch([o("b", "e", "old", 0), o("a", "e", "", 1),
                                o("r", "untouched", "keep", 2)])
        var sequential = batch
        let inputs = [o("unknown", nil, 3), o("b", "e", "new", 4),
                      o("fresh", "baseline", 5), o("a", "e", nil, 6),
                      o("r", "untouched", "keep", 7)]
        let expected = try inputs.compactMap {
            try sequential.observe(reader: $0.reader, entity: $0.entity,
                                   state: $0.state, sequence: $0.sequence)
        }
        let actual = try batch.observeBatch(inputs)
        XCTAssertEqual(actual, expected)
        XCTAssertEqual(actual.map(\.reader), ["b", "a"])
        XCTAssertEqual(actual.map(\.sequence), [4, 6])
        XCTAssertEqual(actual[1].was, "")
        XCTAssertNil(actual[1].now)
        XCTAssertEqual(batch, sequential)
        XCTAssertEqual(batch.entries, sequential.entries)
        let before = batch
        XCTAssertEqual(try batch.observeBatch([]), [])
        XCTAssertEqual(batch, before)
        // Omission must not infer disappearance.
        try batch.observeBatch([o("another", "baseline", 8)])
        XCTAssertTrue(batch.entries.contains { $0.entity == "untouched" && $0.state == "keep" })
    }

    func test_late_refusal_preserves_rows_and_sequence() throws {
        var table = LastSeenTable()
        try table.observe(reader: "r", entity: "e", state: "old", sequence: 0)
        let first = o("e", "new", 1)
        for (bad, error): (LastSeenObservation, LastSeenError) in [
            (o("", "x", "x", 2), .invalidReader),
            (o(String(repeating: "é", count: 65), "x", "x", 2), .invalidReader),
            (o("", "x", 2), .invalidEntity),
            (o(String(repeating: "é", count: 65), "x", 2), .invalidEntity),
            (o("x", String(repeating: "é", count: 1025), 2), .stateTooLarge),
            (o("x", "x", 1), .staleSequence),
            (o("x", nil, 0), .staleSequence)
        ] {
            refuses(&table, [first, bad], error)
        }
        XCTAssertEqual(try table.observeBatch([first]).first?.was, "old")
        XCTAssertEqual(table.lastSequence, 1)
        let oversized = (0...256).map { o(String($0), "", UInt64($0 + 2)) }
        refuses(&table, oversized, .batchTooLarge)
        // Maximum input count is inclusive, including silent baselines.
        XCTAssertEqual(try table.observeBatch(Array(oversized.prefix(256))).count, 0)
        XCTAssertEqual(table.count, 257)
    }

    func test_output_refusal_is_atomic() throws {
        var table = LastSeenTable()
        try table.observeBatch([o("é", "e", "é", 0), o("r", "f", "", 1)])
        let inputs = [o("é", "e", "", 2), o("r", "f", nil, 3)]
        // First diff is 2+1+2+0 = 5 bytes; second is 1+1+0 = 2.
        refuses(&table, inputs, .outputTooLarge, limits: .init(changes: 1))
        refuses(&table, inputs, .outputTooLarge, limits: .init(textBytes: 6))
        refuses(&table, inputs, .outputTooLarge, limits: .init(changes: 0))
        refuses(&table, inputs, .outputTooLarge, limits: .init(textBytes: 0))
        for limit in [LastSeenOutputLimits(changes: -1), .init(textBytes: -1),
                      .init(changes: 257), .init(textBytes: LastSeenTable.maximumBatchOutputBytes + 1),
                      .init(changes: Int.max), .init(textBytes: Int.max)] {
            refuses(&table, [], .outputTooLarge, limits: limit)
        }
        let result = try table.observeBatch(inputs, limits: .init(changes: 2, textBytes: 7))
        XCTAssertEqual(result.count, 2)
        XCTAssertEqual(result[0].now, "")
        XCTAssertNil(result[1].now)
        XCTAssertEqual(try table.observeBatch([o("silent", nil, 4)],
                                             limits: .init(changes: 0, textBytes: 0)), [])

        // Exercise the hard byte and count maxima with every field at its bound.
        var full = LastSeenTable()
        let reader = String(repeating: "é", count: 64)
        let old = String(repeating: "é", count: 1024)
        let new = String(repeating: "x", count: 2048)
        let entities = (0..<256).map { String(repeating: "x", count: 125) + String(format: "%03d", $0) }
        try full.observeBatch(entities.enumerated().map { o(reader, $0.element, old, UInt64($0.offset)) })
        let changes = entities.enumerated().map { o(reader, $0.element, new, UInt64($0.offset + 256)) }
        refuses(&full, changes, .outputTooLarge,
                limits: .init(textBytes: LastSeenTable.maximumBatchOutputBytes - 1))
        XCTAssertEqual(try full.observeBatch(changes).count, 256)
    }

    func test_duplicate_pairs_and_reader_isolation() throws {
        var table = LastSeenTable()
        refuses(&table, [o("e", "", 0), o("e", nil, 1)], .duplicatePair)
        XCTAssertNil(table.lastSequence)
        let composed = "\u{e9}"
        let decomposed = "e\u{301}"
        XCTAssertEqual(composed, decomposed) // Swift equality is intentionally not identity here.
        try table.observeBatch([o(composed, composed, composed, 0),
                                o(decomposed, composed, "reader", 1),
                                o(composed, decomposed, "entity", 2),
                                o("b", composed, "other", 3)])
        XCTAssertEqual(table.count, 4)
        let original = table
        var copy = table
        let result = try copy.observeBatch([o(composed, composed, decomposed, 4),
                                           o("b", composed, nil, 5)])
        XCTAssertEqual(result.count, 2)
        XCTAssertTrue(result[0].was.utf8.elementsEqual(composed.utf8))
        XCTAssertTrue(result[0].now!.utf8.elementsEqual(decomposed.utf8))
        XCTAssertEqual(result[1].was, "other")
        XCTAssertEqual(table, original)
        XCTAssertNotEqual(copy, original)
        // Same exact pair refuses even when the duplicate would be silent.
        refuses(&copy, [o(decomposed, composed, "reader", 6),
                        o(decomposed, composed, "reader", 7)], .duplicatePair)
    }

    func test_disappearance_capacity_and_terminal_sequence() throws {
        var table = LastSeenTable()
        for i in 0..<LastSeenTable.maximumEntries {
            try table.observe(reader: "r", entity: String(i), state: "", sequence: UInt64(i))
        }
        let seq = UInt64(LastSeenTable.maximumEntries)
        refuses(&table, [o("0", "changed", seq), o("new", "", seq + 1)], .capacityExceeded)
        refuses(&table, [o("new", "", seq), o("0", nil, seq + 1)], .capacityExceeded)
        let changes = try table.observeBatch([o("0", nil, seq), o("new", "", seq + 1),
                                             o("unknown", nil, seq + 2)])
        XCTAssertEqual(changes.count, 1)
        XCTAssertEqual(changes[0].was, "")
        XCTAssertNil(changes[0].now)
        XCTAssertEqual(table.count, LastSeenTable.maximumEntries)
        refuses(&table, [o("1", nil, seq + 3), o("unknown", nil, UInt64.max),
                         o("other", nil, UInt64.max)], .staleSequence)
        try table.observeBatch([o("1", nil, seq + 3), o("unknown", nil, UInt64.max)])
        XCTAssertEqual(table.lastSequence, UInt64.max)
        refuses(&table, [o("2", nil, UInt64.max)], .staleSequence)
        refuses(&table, [o("2", nil, 0)], .staleSequence)
        let terminal = table
        XCTAssertEqual(try table.observeBatch([]), [])
        XCTAssertEqual(table, terminal)
        var firstMax = LastSeenTable()
        XCTAssertEqual(try firstMax.observeBatch([o("e", nil, UInt64.max)]), [])
        XCTAssertEqual(firstMax.lastSequence, UInt64.max)
    }
}
