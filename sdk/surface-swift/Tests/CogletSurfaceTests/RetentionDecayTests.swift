import XCTest
import CogletSurface

final class RetentionDecayTests: XCTestCase {
    func testExecutableUsage() throws {
        var table = try RetentionTable(records: [
            RetentionRecord(id: "used", text: "Remember this promise"),
            RetentionRecord(id: "idle", text: "Old chatter"),
            RetentionRecord(id: "pin", text: "Always retain", pinned: true)
        ])
        XCTAssertEqual(try table.records[0].retention(at: 10), 0.5467110653, accuracy: 0.000001)
        try table.use(id: "used", at: 10)
        XCTAssertGreaterThan(try table.records[0].retention(at: 100), 0.25)
        XCTAssertEqual(try table.sweep(at: 100, limit: 3), ["idle"])
        XCTAssertEqual(table.records.map(\.text), ["Remember this promise", "Old chatter", "Always retain"])
        XCTAssertEqual(table.records.count, 3) // The caller decides whether to delete.
    }

    func testFormulaAndInitialStability() throws {
        XCTAssertEqual(try RetentionDecay.retention(elapsed: 0, stability: 1), 1)
        XCTAssertEqual(try RetentionDecay.retention(elapsed: 81.0 / 19, stability: 1),
                       1 / Double(2).squareRoot(), accuracy: 1e-15)
        let episode = try RetentionRecord(id: "e", text: "", weight: 2)
        let fact = try RetentionRecord(id: "f", text: "", kind: .fact, weight: 2)
        XCTAssertEqual(episode.stability, 2)
        XCTAssertEqual(fact.stability, 8)
        XCTAssertGreaterThan(try fact.retention(at: 10), try episode.retention(at: 10))
    }

    func testSubnormalRatiosAndRecoverableOverflow() throws {
        let tiny = Double.leastNonzeroMagnitude
        XCTAssertEqual(try RetentionDecay.retention(elapsed: tiny, stability: tiny),
                       1 / (1 + 19.0 / 81.0).squareRoot(), accuracy: 1e-15)
        // Previously scaling elapsed first rounded 64*tiny to 15*tiny,
        // returning exactly 0.25 and incorrectly excluding this faded record.
        let record = try RetentionRecord(id: "tiny", text: "preserve", stability: tiny, lastUsed: 0)
        let table = try RetentionTable(records: [record])
        XCTAssertLessThan(try record.retention(at: 64 * tiny), 0.25)
        XCTAssertEqual(try table.sweep(at: 64 * tiny, limit: 1), ["tiny"])
        let huge = Double.greatestFiniteMagnitude
        let expected = 1 / (1 + ((19.0 / 81.0) * huge) / 0.5).squareRoot()
        XCTAssertEqual(try RetentionDecay.retention(elapsed: huge, stability: 0.5), expected)
    }

    func testUseImprovesAndPinnedNeverFades() throws {
        var record = try RetentionRecord(id: "e", text: "unaltered\n{you}")
        let before = try record.retention(at: 7)
        try record.use(at: 7)
        XCTAssertEqual(record.stability, 1 + 15 * (1 - before), accuracy: 1e-14)
        XCTAssertEqual(try record.retention(at: 7), 1)
        let first = record.stability
        try record.use(at: 14)
        XCTAssertGreaterThan(record.stability, first)
        XCTAssertGreaterThan(try record.retention(at: 21), before)
        let unchanged = record
        try record.use(at: 14)
        XCTAssertEqual(record, unchanged)
        var pin = try RetentionRecord(id: "pin", text: "", pinned: true)
        XCTAssertEqual(try pin.retention(at: .greatestFiniteMagnitude), 1)
        try pin.use(at: 100)
        XCTAssertEqual(pin.stability, 1)
        XCTAssertEqual(pin.lastUsed, 100)
        XCTAssertThrowsError(try pin.retention(at: 99))
        XCTAssertThrowsError(try pin.retention(at: .infinity))
    }

    func testExactThresholdAndBoundedSweep() throws {
        // Choose a ratio whose floating-point scaled value is exactly 15.
        let threshold = 15 / (19.0 / 81.0)
        let table = try RetentionTable(records: [
            RetentionRecord(id: "z", text: "same", stability: 1, lastUsed: 0),
            RetentionRecord(id: "a", text: "same", stability: 1, lastUsed: 0),
            RetentionRecord(id: "p", text: "same", pinned: true)
        ], capacity: 3)
        XCTAssertEqual(try table.records[0].retention(at: threshold), 0.25)
        XCTAssertEqual(try table.sweep(at: threshold, limit: 3), [])
        XCTAssertEqual(try table.sweep(at: threshold - 0.001, limit: 3), [])
        XCTAssertEqual(try table.sweep(at: threshold + 0.001, limit: 1), ["z"])
        XCTAssertEqual(try table.sweep(at: threshold + 0.001, limit: 3), ["z", "a"])
        XCTAssertEqual(try table.sweep(at: 100, limit: 0), [])
        XCTAssertThrowsError(try table.sweep(at: 100, limit: -1))
        XCTAssertThrowsError(try table.sweep(at: 100, limit: 4))
        XCTAssertEqual(table.records.count, 3)
        XCTAssertEqual(try table.sweep(at: 100, limit: 3), try table.sweep(at: 100, limit: 3))
    }

    func testCapacityDuplicateAndByteIdentity() throws {
        XCTAssertThrowsError(try RetentionTable(capacity: -1))
        XCTAssertThrowsError(try RetentionTable(capacity: 2049))
        var zero = try RetentionTable(capacity: 0)
        let r = try RetentionRecord(id: "r", text: "")
        XCTAssertThrowsError(try zero.insert(r))
        XCTAssertEqual(zero.records, [])
        let records = try (0..<2048).map { try RetentionRecord(id: String($0), text: "") }
        var full = try RetentionTable(records: records)
        let snapshot = full
        XCTAssertThrowsError(try full.insert(r))
        XCTAssertEqual(full, snapshot)
        XCTAssertThrowsError(try RetentionTable(records: [r, r]))
        var one = try RetentionTable(records: [r], capacity: 2)
        let prior = one
        XCTAssertThrowsError(try one.insert(r))
        XCTAssertEqual(one, prior)
        let composed = "\u{e9}"
        let decomposed = "e\u{301}"
        let text = "\u{0}literal \"{id}\" e\u{301}"
        var unicode = try RetentionTable(records: [
            RetentionRecord(id: composed, text: text), RetentionRecord(id: decomposed, text: text)
        ])
        try unicode.use(id: decomposed, at: 10)
        XCTAssertEqual(unicode.records[0].lastUsed, 0)
        XCTAssertEqual(unicode.records[1].lastUsed, 10)
        XCTAssertTrue(unicode.records.allSatisfy { $0.text.utf8.elementsEqual(text.utf8) })
        XCTAssertThrowsError(try RetentionRecord(id: "", text: ""))
        XCTAssertThrowsError(try RetentionRecord(id: String(repeating: "a", count: 129), text: ""))
        _ = try RetentionRecord(id: String(repeating: "é", count: 64), text: String(repeating: "é", count: 1024))
        XCTAssertThrowsError(try RetentionRecord(id: "r", text: String(repeating: "é", count: 1025)))
    }

    func testNumericRefusalsAndAtomicUse() throws {
        for bad in [Double.nan, .infinity, -.infinity, -1, 0] {
            XCTAssertThrowsError(try RetentionRecord(id: "r", text: "", weight: bad))
            XCTAssertThrowsError(try RetentionRecord(id: "r", text: "", stability: bad, lastUsed: 0))
            XCTAssertThrowsError(try RetentionDecay.retention(elapsed: 1, stability: bad))
        }
        for bad in [Double.nan, .infinity, -.infinity, -1] {
            XCTAssertThrowsError(try RetentionRecord(id: "r", text: "", at: bad))
            XCTAssertThrowsError(try RetentionDecay.retention(elapsed: bad, stability: 1))
            var table = try RetentionTable(records: [RetentionRecord(id: "r", text: "")])
            let prior = table
            XCTAssertThrowsError(try table.use(id: "r", at: bad))
            XCTAssertThrowsError(try table.sweep(at: bad, limit: 0))
            XCTAssertEqual(table, prior)
        }
        XCTAssertThrowsError(try RetentionRecord(id: "f", text: "", kind: .fact, weight: .greatestFiniteMagnitude))
        XCTAssertThrowsError(try RetentionDecay.retention(elapsed: .greatestFiniteMagnitude, stability: .leastNonzeroMagnitude))
        var record = try RetentionRecord(id: "r", text: "", stability: .greatestFiniteMagnitude, lastUsed: 0)
        let original = record
        XCTAssertThrowsError(try record.use(at: .greatestFiniteMagnitude))
        XCTAssertEqual(record, original)
        var table = try RetentionTable(records: [record, RetentionRecord(id: "later", text: "", at: 10)])
        let before = table
        XCTAssertThrowsError(try table.use(id: "r", at: .greatestFiniteMagnitude))
        XCTAssertThrowsError(try table.use(id: "missing", at: 10))
        XCTAssertThrowsError(try table.use(id: "later", at: 9))
        // Validate past output limit, including zero; no hidden global time change.
        XCTAssertThrowsError(try table.sweep(at: 9, limit: 0))
        XCTAssertEqual(table, before)
    }

    func testDeterministicReplayAndValueCopies() throws {
        func replay() throws -> [RetentionTable] {
            var table = try RetentionTable(records: [
                RetentionRecord(id: "b", text: "original"), RetentionRecord(id: "a", text: "original")
            ])
            var states = [table]
            for time in [7.0, 14, 21, 28] {
                try table.use(id: "a", at: time)
                XCTAssertEqual(try table.sweep(at: time, limit: 2), [])
                states.append(table)
            }
            return states
        }
        let expected = try replay()
        for _ in 0..<5 { XCTAssertEqual(try replay(), expected) }
        var copy = expected[0]
        try copy.use(id: "b", at: 10)
        XCTAssertNotEqual(copy, expected[0])
        XCTAssertEqual(expected[0].records.map(\.lastUsed), [0, 0])
        XCTAssertEqual(copy.records.map(\.id), ["b", "a"])
    }
}
