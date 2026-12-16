import XCTest
import CogletSurface

final class ThinkHygieneTests: XCTestCase {
    private func refused(_ reason: ThinkRefusal, _ operation: () throws -> Void,
                         file: StaticString = #filePath, line: UInt = #line) {
        XCTAssertThrowsError(try operation(), file: file, line: line) {
            XCTAssertEqual($0 as? ThinkRefusal, reason, file: file, line: line)
        }
    }

    func testReorderedObjectKeysRefuseDuplicateCall() throws {
        var think = ThinkHygiene(workLimit: 100_000)
        var executions = 0
        // Public caller loop: reserve BEFORE simulated execution. Failure after
        // admission does not make a possibly-entered call safe to execute again.
        func execute(_ args: WatchValue) throws {
            try think.admitTool("move", arguments: args)
            executions += 1
        }
        try execute(.object([.init("z", .integer(2)), .init("a", .object([
            .init("x", .bool(true)), .init("y", .null)
        ]))]))
        refused(.duplicateTool) {
            try execute(.object([.init("a", .object([
                .init("y", .null), .init("x", .bool(true))
            ])), .init("z", .unsigned(2))]))
        }
        XCTAssertEqual(executions, 1)
        XCTAssertEqual(think.callCount, 1)
    }

    func testRefusalLeavesBudgetAndHistoryUnchanged() throws {
        var think = ThinkHygiene(workLimit: 100)
        try think.admitTool("t", arguments: .null)
        let used = think.usedWork, bytes = think.historyBytes, count = think.callCount
        func unchanged() {
            XCTAssertEqual(think.usedWork, used)
            XCTAssertEqual(think.historyBytes, bytes)
            XCTAssertEqual(think.callCount, count)
            XCTAssertFalse(think.stopped)
        }
        refused(.duplicateTool) { try think.admitTool("t", arguments: .null) }; unchanged()
        refused(.invalidCall) { try think.admitTool("", arguments: .null) }; unchanged()
        refused(.invalidCall) {
            try think.admitTool("t", arguments: .object([.init("x", .null), .init("x", .bool(true))]))
        }; unchanged()
        refused(.limit) { try think.admitTool(String(repeating: "x", count: 4097), arguments: .null) }; unchanged()
        refused(.budget) { try think.chargeThinking(101) }; unchanged()
        refused(.budget) { _ = try think.checkReply("abcabcabc") }; unchanged()
        refused(.limit) { _ = try think.recall(Array(repeating: 0, count: 513)) }; unchanged()
        refused(.limit) { _ = try think.checkReply(String(repeating: "a", count: 4097)) }; unchanged()
        // Exhaustion also refuses a fresh tool without reserving its history.
        try think.chargeThinking(100 - used)
        refused(.budget) { try think.admitTool("fresh", arguments: .null) }
        XCTAssertEqual(think.usedWork, 100)
        XCTAssertEqual(think.historyBytes, bytes)
        XCTAssertEqual(think.callCount, count)
    }

    func testEmptyRecallIsExplicit() throws {
        var think = ThinkHygiene(workLimit: 4)
        let empty = try think.recall([String]())
        guard case .foundNothing = empty else { return XCTFail("empty recall must be explicit") }
        XCTAssertEqual(empty.message, "Recall found nothing.")
        let found = try think.recall(["one", "two"])
        guard case .found(let values) = found else { return XCTFail("missing results") }
        XCTAssertEqual(values, ["one", "two"])
        XCTAssertNil(found.message)
        XCTAssertEqual(think.usedWork, 4)
        refused(.budget) { _ = try think.recall([String]()) }
    }

    func testRepeatedStreamingReplyLatchesStop() throws {
        var think = ThinkHygiene(workLimit: 100_000)
        var accumulated = ""
        for chunk in ["prefix go", "go", "go"] {
            accumulated += chunk
            let decision = try think.checkReply(accumulated)
            XCTAssertEqual(decision, chunk == "go" && accumulated.hasSuffix("gogogo") ? .stop : .proceed)
        }
        XCTAssertTrue(think.stopped)
        let used = think.usedWork
        refused(.stopped) { _ = try think.checkReply("fresh reply") }
        refused(.stopped) { try think.admitTool("t", arguments: .null) }
        refused(.stopped) { _ = try think.recall([Int]()) }
        refused(.stopped) { try think.chargeThinking(0) }
        XCTAssertEqual(think.usedWork, used)
        XCTAssertEqual(think.callCount, 0)
    }

    func testNewThinkIsOnlyReset() throws {
        var think = ThinkHygiene(workLimit: 10_000)
        try think.admitTool("t", arguments: .null)
        try think.chargeThinking(5) // next repair turn uses the SAME budget
        _ = try think.recall([Int]())
        XCTAssertGreaterThan(think.usedWork, 5)
        refused(.duplicateTool) { try think.admitTool("t", arguments: .null) }
        XCTAssertEqual(try think.checkReply("xxx"), .stop)
        let previous = think
        think = ThinkHygiene(workLimit: 10_000) // explicit genuinely new think
        XCTAssertEqual(think.usedWork, 0)
        XCTAssertFalse(think.stopped)
        XCTAssertEqual(think.callCount, 0)
        XCTAssertEqual(think.historyBytes, 0)
        try think.admitTool("t", arguments: .null)
        XCTAssertTrue(previous.stopped)
        XCTAssertEqual(previous.callCount, 1)
    }

    func testIdentityPreservesTypesArrayOrderAndUTF8() throws {
        var think = ThinkHygiene(workLimit: 100_000)
        for argument: WatchValue in [.null, .bool(false), .unsigned(0), .string("0"),
                                    .array([.integer(1), .integer(2)]),
                                    .array([.integer(2), .integer(1)]),
                                    .string("é"), .string("e\u{301}"),
                                    .object([.init("é", .null)]),
                                    .object([.init("e\u{301}", .null)])] {
            try think.admitTool("t", arguments: argument)
        }
        try think.admitTool("é", arguments: .null)
        try think.admitTool("e\u{301}", arguments: .null)
        XCTAssertEqual(think.callCount, 12)
        refused(.duplicateTool) { try think.admitTool("t", arguments: .integer(0)) }
    }

    func testBoundedHistoryAndTraversalNeverEvict() throws {
        var think = ThinkHygiene(workLimit: UInt64.max)
        for n in 0..<ThinkHygiene.maxCalls { try think.admitTool("t", arguments: .integer(Int64(n))) }
        let bytes = think.historyBytes, used = think.usedWork
        refused(.limit) { try think.admitTool("new", arguments: .null) }
        refused(.duplicateTool) { try think.admitTool("t", arguments: .integer(0)) }
        XCTAssertEqual(think.historyBytes, bytes)
        XCTAssertEqual(think.usedWork, used)
        var deep: WatchValue = .null
        for _ in 0...ThinkHygiene.maxDepth { deep = .array([deep]) }
        var fresh = ThinkHygiene(workLimit: UInt64.max)
        refused(.limit) { try fresh.admitTool("t", arguments: deep) }
        refused(.limit) {
            try fresh.admitTool("t", arguments: .array(Array(repeating: .null, count: 512)))
        }
        for n in 0..<8 {
            try fresh.admitTool(String(n), arguments: .string(String(repeating: "x", count: 4000)))
        }
        refused(.limit) { try fresh.admitTool("9", arguments: .string(String(repeating: "x", count: 4000))) }
        XCTAssertEqual(fresh.callCount, 8)
        XCTAssertLessThanOrEqual(fresh.historyBytes, ThinkHygiene.maxHistoryBytes)
    }

    func testReplyUnicodeAndShortRunBoundaries() throws {
        var think = ThinkHygiene(workLimit: UInt64.max)
        XCTAssertEqual(try think.checkReply("éé"), .proceed)
        XCTAssertEqual(try think.checkReply("ééé"), .stop)
        var fresh = ThinkHygiene(workLimit: UInt64.max)
        let longRun = "abcdefghijklmnopqrstuvwxyz0123456789"
        XCTAssertEqual(try fresh.checkReply(longRun + longRun + longRun), .proceed)
        XCTAssertEqual(try fresh.checkReply(""), .proceed)
        XCTAssertEqual(try fresh.checkReply("ababab"), .stop)
    }
}
