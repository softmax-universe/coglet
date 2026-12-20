import Foundation
import XCTest
import CogletSurface

final class CompactingPromptTests: XCTestCase {
    private let prose = "old e\u{301} notes\n"
    private let summary = "digest\n"
    private let retained = "KEEP\r\n"

    private func planning(_ goal: String = "first") -> PlanningPrompt {
        PlanningPrompt(identity: "é agent", instructions: "fixed instructions", kit: ["read", "act"],
            replySchema: .object([(key: "type", value: .string("object"))]),
            observations: .string("now"), events: .array([]), goals: .string(goal), program: .null)
    }

    private func assembler(limit: Int = CompactingPrompt.maxInputBytes, staged: Bool = true) throws -> CompactingPrompt {
        let controller = try PrefixController(prefix: prose + retained, cutBytes: prose.utf8.count,
            nowMilliseconds: 10, trustedExpiresMilliseconds: 100, hardCeilingBasisPoints: 9000)
        var result = try CompactingPrompt(controller: controller, stableSystem: planning().build().system,
                                          inputByteLimit: limit)
        if staged {
            try result.stage(nowMilliseconds: 11,
                summary: PrefixSummary(binding: result.controller.binding, text: summary))
        }
        return result
    }

    private func occupancy(_ used: UInt64 = 89) -> PrefixOccupancy { .init(used: used, capacity: 100) }

    private func snapshot(_ a: CompactingPrompt) throws -> Data {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys]
        return try encoder.encode(a)
    }

    private func restore(_ a: CompactingPrompt) throws -> CompactingPrompt {
        try JSONDecoder().decode(CompactingPrompt.self, from: snapshot(a))
    }

    private func bytes(_ actual: String?, _ expected: String, file: StaticString = #filePath, line: UInt = #line) {
        XCTAssertEqual(actual.map { Array($0.utf8) }, Array(expected.utf8), file: file, line: line)
    }

    func testWarmAssemblyPreservesExactSystemBytesAcrossTailChanges() throws {
        var a = try assembler()
        let original = prose + retained + planning().build().system
        let job = a.controller.staged
        for (now, goal): (UInt64, String) in [(11, "first"), (50, "é"), (99, "e\u{301}\nnew")] {
            let tail = planning(goal).gatewayInput()["user"]!
            let built = try a.assemble(nowMilliseconds: now, occupancy: occupancy(), userTail: tail)
            XCTAssertEqual(built.decision, .preserved)
            XCTAssertEqual(Set(try XCTUnwrap(built.input).keys), ["system", "user"])
            bytes(built.input?["system"], original)
            bytes(built.input?["user"], tail)
            XCTAssertEqual(a.controller.staged, job)
            XCTAssertEqual(a.controller.generation, 0)
        }
    }

    func testExpiryActivatesBoundSummaryExactlyOnce() throws {
        var a = try assembler()
        let oldJob = try XCTUnwrap(a.controller.staged)
        let expected = summary + retained + planning().build().system
        let built = try a.assemble(nowMilliseconds: 100, occupancy: occupancy(), userTail: "tail")
        XCTAssertEqual(built.decision, .activated)
        bytes(built.input?["system"], expected)
        bytes(built.input?["user"], "tail")
        XCTAssertEqual(a.controller.generation, 1)
        XCTAssertNil(a.controller.staged)
        let next = try a.assemble(nowMilliseconds: 101, occupancy: occupancy(), userTail: "next")
        XCTAssertEqual(next.decision, .needsSummary)
        XCTAssertNil(next.input)
        let before = try snapshot(a)
        XCTAssertThrowsError(try a.stage(nowMilliseconds: 101, summary: oldJob))
        XCTAssertEqual(try snapshot(a), before)
        try a.setExpiry(nowMilliseconds: 101, trustedExpiresMilliseconds: 200)
        let warm = try a.assemble(nowMilliseconds: 102, occupancy: occupancy(), userTail: "next")
        XCTAssertEqual(warm.decision, .preserved)
        bytes(warm.input?["system"], expected)
        XCTAssertEqual(a.controller.generation, 1)
    }

    func testHardCeilingActivatesBeforeExpiry() throws {
        var a = try assembler()
        XCTAssertEqual(try a.assemble(nowMilliseconds: 11, occupancy: occupancy(89), userTail: "x").decision, .preserved)
        let built = try a.assemble(nowMilliseconds: 12, occupancy: occupancy(90), userTail: "y")
        XCTAssertEqual(built.decision, .activated)
        bytes(built.input?["system"], summary + retained + planning().build().system)
        XCTAssertEqual(a.controller.generation, 1)
        XCTAssertNil(a.controller.staged)
    }

    func testAssemblyRefusalPreservesControllerAndStagedSummary() throws {
        // The compacted input fits exactly; one extra UTF-8 byte must refuse atomically.
        let limit = (summary + retained + planning().build().system + "é").utf8.count
        for now: UInt64 in [12, 100] {
            var a = try assembler(limit: limit)
            let before = try snapshot(a)
            XCTAssertThrowsError(try a.assemble(nowMilliseconds: now, occupancy: occupancy(90), userTail: "éx")) {
                XCTAssertEqual($0 as? PrefixCompactionError, .limit("assembled input"))
            }
            XCTAssertEqual(try snapshot(a), before)
            let built = try a.assemble(nowMilliseconds: now, occupancy: occupancy(90), userTail: "é")
            XCTAssertEqual(built.decision, .activated)
            bytes(built.input?["user"], "é")
        }
        var warm = try assembler()
        let before = try snapshot(warm)
        XCTAssertThrowsError(try warm.assemble(nowMilliseconds: 50, occupancy: occupancy(),
            userTail: String(repeating: "x", count: CompactingPrompt.maxInputBytes)))
        XCTAssertEqual(try snapshot(warm), before)
        XCTAssertThrowsError(try warm.assemble(nowMilliseconds: 10, occupancy: occupancy(), userTail: ""))
        XCTAssertThrowsError(try warm.assemble(nowMilliseconds: 100, occupancy: .init(used: 101, capacity: 100), userTail: ""))
        XCTAssertEqual(try snapshot(warm), before)
    }

    func testRestoredAssemblerProducesIdenticalInput() throws {
        var a = try assembler()
        var b = try restore(a)
        for (now, used): (UInt64, UInt64) in [(11, 89), (99, 89), (100, 89), (101, 90)] {
            b = try restore(b)
            let left = try a.assemble(nowMilliseconds: now, occupancy: occupancy(used), userTail: "e\u{301}\(now)")
            let right = try b.assemble(nowMilliseconds: now, occupancy: occupancy(used), userTail: "e\u{301}\(now)")
            XCTAssertEqual(left.decision, right.decision)
            XCTAssertEqual(left.input?.count, right.input?.count)
            for key in ["system", "user"] {
                XCTAssertEqual(left.input?[key].map { Array($0.utf8) }, right.input?[key].map { Array($0.utf8) })
            }
            XCTAssertEqual(try snapshot(a), try snapshot(b))
        }
    }

    func testMissingSummaryNeverProducesSubmittableInput() throws {
        for (now, used): (UInt64, UInt64) in [(11, 90), (100, 0)] {
            var a = try assembler(staged: false)
            let built = try a.assemble(nowMilliseconds: now, occupancy: occupancy(used), userTail: "small")
            XCTAssertEqual(built.decision, .needsSummary)
            XCTAssertNil(built.input)
            XCTAssertEqual(a.controller.generation, 0)
            bytes(a.controller.prefix, prose + retained)
            try a.stage(nowMilliseconds: now,
                summary: PrefixSummary(binding: a.controller.binding, text: summary))
            XCTAssertEqual(try a.assemble(nowMilliseconds: now, occupancy: occupancy(used), userTail: "small").decision, .activated)
        }
    }

    func testInvalidConfigurationAndCorruptRestoreFailClosed() throws {
        let valid = try assembler()
        for limit in [0, -1, Int.max, CompactingPrompt.maxInputBytes + 1, 1] {
            XCTAssertThrowsError(try CompactingPrompt(controller: valid.controller, stableSystem: valid.stableSystem,
                inputByteLimit: limit))
        }
        let original = try XCTUnwrap(JSONSerialization.jsonObject(with: snapshot(valid)) as? [String: Any])
        for key in original.keys {
            var corrupt = original
            corrupt.removeValue(forKey: key)
            XCTAssertThrowsError(try JSONDecoder().decode(CompactingPrompt.self,
                from: JSONSerialization.data(withJSONObject: corrupt)))
        }
        for (key, value): (String, Any) in [("extra", true), ("inputByteLimit", -1),
            ("inputByteLimit", Int.max), ("stableSystem", String(repeating: "x", count: CompactingPrompt.maxInputBytes + 1))] {
            var corrupt = original
            corrupt[key] = value
            XCTAssertThrowsError(try JSONDecoder().decode(CompactingPrompt.self,
                from: JSONSerialization.data(withJSONObject: corrupt)))
        }
    }
}
