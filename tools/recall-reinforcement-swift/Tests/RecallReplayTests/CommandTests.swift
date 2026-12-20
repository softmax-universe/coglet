import Foundation
import XCTest

final class CommandTests: XCTestCase {
    let day: UInt64 = 86_400_000
    var executable: URL {
        URL(fileURLWithPath: CommandLine.arguments[0]).deletingLastPathComponent()
            .appendingPathComponent("RecallReplay")
    }
    func encode(_ value: Any) throws -> Data {
        try JSONSerialization.data(withJSONObject: value, options: [.sortedKeys])
    }
    func recording(_ operations: [[String: Any]], batch: [String: Any]? = nil) -> [String: Any] {
        ["version": 1, "batch": batch ?? ["records": [], "logicalTimeMS": 0], "operations": operations]
    }
    func initialize(_ id: String = "e", kind: String = "episode", pinned: Bool = false,
                    now: UInt64 = 0, weight: UInt32 = 1000) -> [String: Any] {
        ["op": "initialize", "nowMS": now, "id": id, "text": "plan offline", "tags": [],
         "kind": kind, "weightPermille": weight, "pinned": pinned]
    }
    func select(now: UInt64 = 0, seed: UInt64 = 0, limit: Int = 8) -> [String: Any] {
        ["op": "select", "nowMS": now, "text": "plan", "tags": [], "seed": seed,
         "limit": limit, "forgetfulnessPermille": 1000]
    }
    func touch(_ ids: [String] = ["e"], now: UInt64 = 0) -> [String: Any] {
        ["op": "touch", "nowMS": now, "ids": ids, "forgetfulnessPermille": 1000]
    }
    // Every assertion goes through the real executable. Input is a caller-owned
    // read-only file handle, not an in-process replay shortcut.
    func run(_ data: Data, success: Bool = true, file: StaticString = #filePath,
             line: UInt = #line) throws -> Data {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        let input = dir.appendingPathComponent("input.json")
        let output = dir.appendingPathComponent("output.json")
        let error = dir.appendingPathComponent("stderr")
        try data.write(to: input)
        XCTAssertTrue(FileManager.default.createFile(atPath: output.path, contents: nil))
        XCTAssertTrue(FileManager.default.createFile(atPath: error.path, contents: nil))
        let stdin = try FileHandle(forReadingFrom: input)
        let stdout = try FileHandle(forWritingTo: output)
        let stderr = try FileHandle(forWritingTo: error)
        defer { try? stdin.close(); try? stdout.close(); try? stderr.close() }
        let process = Process()
        process.executableURL = executable
        process.standardInput = stdin
        process.standardOutput = stdout
        process.standardError = stderr
        // Deliberately no provider/network configuration required.
        process.environment = ["LANG": "C"]
        try process.run()
        process.waitUntilExit()
        let result = try Data(contentsOf: output)
        XCTAssertEqual(try Data(contentsOf: input), data, "input changed", file: file, line: line)
        XCTAssertEqual(process.terminationReason, .exit, file: file, line: line)
        let errorData = try Data(contentsOf: error)
        if success {
            XCTAssertEqual(process.terminationStatus, 0,
                String(decoding: errorData, as: UTF8.self), file: file, line: line)
            XCTAssertEqual(try Data(contentsOf: error).count, 0, file: file, line: line)
        } else {
            XCTAssertNotEqual(process.terminationStatus, 0, file: file, line: line)
            XCTAssertTrue(result.isEmpty, "partial output on refusal", file: file, line: line)
        }
        return result
    }
    func replay(_ operations: [[String: Any]], batch: [String: Any]? = nil) throws -> [String: Any] {
        let data = try run(encode(recording(operations, batch: batch)))
        return try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
    }
    func batch(_ result: [String: Any]) throws -> [String: Any] {
        try XCTUnwrap(result["batch"] as? [String: Any])
    }
    func records(_ result: [String: Any]) throws -> [[String: Any]] {
        try XCTUnwrap(batch(result)["records"] as? [[String: Any]])
    }
    func number(_ value: Any?) throws -> UInt64 { try XCTUnwrap(value as? NSNumber).uint64Value }

    func testEpisodeFactInitializationAndRetainedClock() throws {
        let result = try replay([initialize(now: 7), initialize("f", kind: "fact", now: 8, weight: 2000)])
        let r = try records(result)
        XCTAssertEqual(r.count, 2)
        XCTAssertEqual(try number(r[0]["stabilityMS"]), day)
        XCTAssertEqual(try number(r[1]["stabilityMS"]), 8 * day)
        XCTAssertEqual(try number(r[0]["uses"]), 0)
        XCTAssertEqual(try number(r[0]["createdMS"]), 7)
        XCTAssertEqual(try number(r[1]["lastUsedMS"]), 8)
        XCTAssertEqual(try number(batch(result)["logicalTimeMS"]), 8)
    }
    func testTenDayVectorSelectionNeverTouchesAndExplicitTouch() throws {
        let initial = try batch(replay([initialize()]))
        let selected = try replay([select(now: 10 * day)], batch: initial)
        XCTAssertEqual(try encode(batch(selected)), try encode(initial))
        let selections = try XCTUnwrap(selected["selections"] as? [[String: Any]])
        let hits = try XCTUnwrap(selections[0]["hits"] as? [[String: Any]])
        XCTAssertEqual(hits.first?["id"] as? String, "e")
        XCTAssertEqual(try number(hits.first?["chancePPM"]), 546711)
        let touched = try replay([select(now: 10 * day), touch(now: 10 * day)], batch: initial)
        let r = try XCTUnwrap(records(touched).first)
        XCTAssertEqual(try number(r["stabilityMS"]), 673862544)
        XCTAssertEqual(try number(r["uses"]), 1)
        XCTAssertEqual(try number(r["lastUsedMS"]), 10 * day)
        XCTAssertEqual(try number(batch(touched)["logicalTimeMS"]), 10 * day)
    }
    func testPinnedAndUnusedRecordsAndReplayDeterminism() throws {
        let operations = [initialize(pinned: true), initialize("other", kind: "fact"),
                          select(now: 10 * day), touch(now: 10 * day)]
        let input = try encode(recording(operations))
        let first = try run(input)
        XCTAssertEqual(first, try run(input))
        let result = try XCTUnwrap(JSONSerialization.jsonObject(with: first) as? [String: Any])
        let r = try records(result)
        XCTAssertEqual(try number(r[0]["stabilityMS"]), day)
        XCTAssertEqual(try number(r[0]["uses"]), 1)
        XCTAssertEqual(try number(r[1]["uses"]), 0)
        XCTAssertEqual(try number(r[1]["lastUsedMS"]), 0)
        // Exported batch is accepted as the next caller-owned input.
        let retained = try batch(result)
        XCTAssertEqual(try encode(batch(replay([], batch: retained))), try encode(retained))
    }
    func testDuplicateUnknownAndUnselectedIDsAtomicRefusal() throws {
        for operations in [
            [initialize(), initialize()],
            [initialize(), select(), touch(["e", "e"])],
            [initialize(), select(), touch(["unknown"])],
            [initialize(), select(limit: 0), touch()],
            [initialize(), touch()],
            [initialize(), select(), touch(), touch()]
        ] { _ = try run(encode(recording(operations)), success: false) }
        var initial = try batch(replay([initialize()]))
        let r = try XCTUnwrap(initial["records"] as? [[String: Any]])
        initial["records"] = r + r
        _ = try run(encode(recording([], batch: initial)), success: false)
    }
    func testRegressedFutureAndMalformedStateAtomicRefusal() throws {
        _ = try run(encode(recording([initialize(now: 10), select(now: 9)])), success: false)
        _ = try run(encode(recording([initialize(), select(now: 10), touch(now: 9)])), success: false)
        let initial = try batch(replay([initialize(now: 10)]))
        for (key, value) in [("createdMS", UInt64(11)), ("lastUsedMS", UInt64(11)),
                             ("stabilityMS", UInt64(0)), ("stabilityMS", UInt64.max)] {
            var changed = initial
            var r = try XCTUnwrap(changed["records"] as? [[String: Any]])
            r[0][key] = value
            changed["records"] = r
            _ = try run(encode(recording([], batch: changed)), success: false)
        }
        _ = try run(encode(recording([select(now: 9)], batch: initial)), success: false)
        _ = try run(encode(recording([initialize("x", now: 9)], batch: initial)), success: false)
    }
    func testStrictJSONKeysTypesAndOverflow() throws {
        let good = String(decoding: try encode(recording([])), as: UTF8.self)
        let bad = [
            good.replacingOccurrences(of: "\"version\":1", with: "\"version\":1,\"version\":1"),
            good.replacingOccurrences(of: "\"version\":1", with: "\"version\":1,\"\\u0076ersion\":1"),
            good.replacingOccurrences(of: "\"version\":1", with: "\"version\":true"),
            good.replacingOccurrences(of: "\"version\":1", with: "\"version\":1.0"),
            good.replacingOccurrences(of: "\"version\":1", with: "\"version\":1e0"),
            good.replacingOccurrences(of: "\"version\":1", with: "\"version\":-1"),
            good.replacingOccurrences(of: "\"version\":1", with: "\"version\":18446744073709551616"),
            good.replacingOccurrences(of: "\"version\":1", with: "\"version\":01"),
            good.replacingOccurrences(of: "\"logicalTimeMS\":0", with: "\"logicalTimeMS\":0,\"extra\":0"),
            good + "{}", good + "null", "[" + good, "{\"x\":null}"
        ]
        for input in bad { _ = try run(Data(input.utf8), success: false) }
        var op = initialize()
        op["extra"] = "not allowed"
        _ = try run(encode(recording([op])), success: false)
        op = initialize()
        op["weightPermille"] = UInt64(UInt32.max) + 1
        _ = try run(encode(recording([op])), success: false)
        op = initialize()
        op["pinned"] = 1
        _ = try run(encode(recording([op])), success: false)
        op = initialize()
        op["kind"] = "unknown"
        _ = try run(encode(recording([op])), success: false)
        var state = try batch(replay([initialize()]))
        var r = try XCTUnwrap(state["records"] as? [[String: Any]])
        r[0]["extra"] = 0
        state["records"] = r
        _ = try run(encode(recording([], batch: state)), success: false)
    }
    func testByteDepthCountAndSDKFieldBounds() throws {
        _ = try run(Data(repeating: 32, count: 8 * 1024 * 1024 + 1), success: false)
        _ = try run(Data((String(repeating: "[", count: 14) + "0" + String(repeating: "]", count: 14)).utf8), success: false)
        _ = try run(encode(recording(Array(repeating: select(), count: 257))), success: false)
        for (key, value) in [("id", String(repeating: "a", count: 129)),
                             ("text", String(repeating: "x", count: 2049)), ("text", "")] {
            var op = initialize()
            op[key] = value
            _ = try run(encode(recording([op])), success: false)
        }
        var op = initialize()
        op["tags"] = Array(repeating: "tag", count: 9)
        _ = try run(encode(recording([op])), success: false)
        var tooMany = try batch(replay([initialize()]))
        tooMany["records"] = Array(repeating: (tooMany["records"] as! [[String: Any]])[0], count: 2049)
        _ = try run(encode(recording([], batch: tooMany)), success: false)
    }
    func testUInt64MaximumAndEmptyTouchClock() throws {
        let result = try replay([initialize(now: UInt64.max), select(now: UInt64.max), touch([], now: UInt64.max)])
        XCTAssertEqual(try number(batch(result)["logicalTimeMS"]), UInt64.max)
        let emptyTouch = try replay([initialize(), select(now: 5), touch([], now: 6)])
        XCTAssertEqual(try number(batch(emptyTouch)["logicalTimeMS"]), 6)
        XCTAssertEqual(try number(records(emptyTouch)[0]["uses"]), 0)
    }
}
