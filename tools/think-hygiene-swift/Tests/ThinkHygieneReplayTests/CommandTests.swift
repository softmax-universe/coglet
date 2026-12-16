import Foundation
import XCTest

final class CommandTests: XCTestCase {
    struct Run { let status: Int32; let out: Data; let err: Data }
    func run(_ data: Data, args: [String] = []) throws -> Run {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        let input = dir.appendingPathComponent("in")
        let output = dir.appendingPathComponent("out")
        let error = dir.appendingPathComponent("err")
        try data.write(to: input)
        FileManager.default.createFile(atPath: output.path, contents: nil)
        FileManager.default.createFile(atPath: error.path, contents: nil)
        let stdin = try FileHandle(forReadingFrom: input)
        let stdout = try FileHandle(forWritingTo: output)
        let stderr = try FileHandle(forWritingTo: error)
        defer { try? stdin.close(); try? stdout.close(); try? stderr.close() }
        let process = Process()
        var binary = URL(fileURLWithPath: CommandLine.arguments[0]).deletingLastPathComponent()
        if binary.pathExtension == "xctest" { binary.deleteLastPathComponent() }
        if binary.lastPathComponent == "MacOS" {
            binary.deleteLastPathComponent(); binary.deleteLastPathComponent(); binary.deleteLastPathComponent()
        }
        process.executableURL = binary.appendingPathComponent("think-hygiene-replay")
        process.arguments = args
        process.standardInput = stdin; process.standardOutput = stdout; process.standardError = stderr
        try process.run(); process.waitUntilExit()
        return try Run(status: process.terminationStatus, out: Data(contentsOf: output), err: Data(contentsOf: error))
    }
    func document(_ ops: [String]) -> Data {
        Data(("{\"provenance\":\"caller-export\",\"operations\":[" + ops.joined(separator: ",") + "]}").utf8)
    }
    func new(_ id: String = "t1", _ limit: String = "18446744073709551615") -> String {
        "{\"op\":\"newThink\",\"id\":\"\(id)\",\"workLimit\":\(limit)}"
    }
    func tool(_ args: String, name: String = "t") -> String {
        "{\"op\":\"tool\",\"tool\":\"\(name)\",\"arguments\":\(args)}"
    }
    func thinking(_ n: String) -> String { "{\"op\":\"thinking\",\"units\":\(n)}" }
    func reply(_ text: String) -> String { "{\"op\":\"reply\",\"accumulated\":\"\(text)\"}" }
    func recall(_ items: String = "") -> String { "{\"op\":\"recall\",\"results\":[\(items)]}" }
    func rows(_ r: Run, file: StaticString = #filePath, line: UInt = #line) throws -> [[String: Any]] {
        XCTAssertEqual(r.status, 0, file: file, line: line)
        XCTAssertTrue(r.err.isEmpty, file: file, line: line)
        return try r.out.split(separator: 10).map {
            try XCTUnwrap(JSONSerialization.jsonObject(with: Data($0)) as? [String: Any])
        }
    }
    func decisions(_ ops: [String]) throws -> [String] {
        try rows(run(document(ops))).map { $0["decision"] as! String }
    }
    func reject(_ data: Data, args: [String] = [], file: StaticString = #filePath, line: UInt = #line) throws {
        let r = try run(data, args: args)
        XCTAssertNotEqual(r.status, 0, file: file, line: line)
        XCTAssertTrue(r.out.isEmpty, file: file, line: line)
        XCTAssertEqual(r.err, Data("think-hygiene-replay: refused\n".utf8), file: file, line: line)
    }
    func testReorderedKeyDuplicateNeverAdmitted() throws {
        let ops = [new(), tool("{\"b\":[1,true,null],\"a\":-1}"),
                   tool("{\"a\":-1,\"b\":[1,true,null]}"), tool("{\"a\":-2}")]
        let r = try rows(run(document(ops)))
        XCTAssertEqual(r.map { $0["decision"] as! String },
                       ["newThink", "admitted", "refused:duplicateTool", "admitted", "final"])
        XCTAssertEqual(r[1]["usedWork"] as? UInt64, r[2]["usedWork"] as? UInt64)
        XCTAssertEqual(r[2]["callCount"] as? Int, 1)
        // Canonically-equivalent Unicode keys remain distinct UTF-8 identities.
        XCTAssertEqual(try decisions([new(), tool("{\"é\":1,\"e\\u0301\":2}")])[1], "admitted")
    }
    func testBudgetSharedAcrossRepairTurnsAndRefusalsDoNotCharge() throws {
        let r = try rows(run(document([new("t1", "10"), thinking("4"), recall(),
                                     thinking("5"), thinking("1"), tool("null") ])))
        XCTAssertEqual(r.map { $0["decision"] as! String },
                       ["newThink", "admitted", "foundNothing", "admitted", "refused:budget", "refused:budget", "final"])
        XCTAssertEqual(r.last?["usedWork"] as? Int, 10)
        XCTAssertEqual(r.last?["callCount"] as? Int, 0)
    }
    func testEmptyRecallAndLatchedAccumulatedReplyStopWithExplicitReset() throws {
        let r = try rows(run(document([new(), recall(), reply("ha"), reply("haha"), reply("hahaha"),
            thinking("0"), recall(), tool("null"), reply("safe"), new("t2"), tool("null"), tool("null") ])))
        XCTAssertEqual(r.map { $0["decision"] as! String }, ["newThink", "foundNothing", "proceed", "proceed", "stop",
            "refused:stopped", "refused:stopped", "refused:stopped", "refused:stopped", "newThink", "admitted",
            "refused:duplicateTool", "final"])
        for row in r[5...8] {
            XCTAssertEqual(row["usedWork"] as? UInt64, r[4]["usedWork"] as? UInt64)
            XCTAssertEqual(row["stopped"] as? Bool, true)
        }
        XCTAssertEqual(r[9]["usedWork"] as? Int, 0)
        XCTAssertEqual(r[9]["stopped"] as? Bool, false)
    }
    func testStrictIntegerBoundaries() throws {
        XCTAssertEqual(try decisions([new(), thinking("18446744073709551615"), thinking("1")]),
                       ["newThink", "admitted", "refused:budget", "final"])
        XCTAssertEqual(try decisions([new(), tool("[-9223372036854775808,18446744073709551615]")])[1], "admitted")
        for bad in ["18446744073709551616", "-9223372036854775809", "1.0", "1e0", "+1", "01", "-0", "--1"] {
            try reject(document([new(), tool(bad)]))
        }
        for bad in ["-1", "true", "null", "\"1\""] { try reject(document([new(), thinking(bad)])) }
    }
    func testSDKDepthNodesAndCanonicalBytesBoundaries() throws {
        func nest(_ n: Int) -> String { String(repeating: "[", count: n) + "null" + String(repeating: "]", count: n) }
        XCTAssertEqual(try decisions([new(), tool(nest(16))])[1], "admitted")
        XCTAssertEqual(try decisions([new(), tool(nest(17))])[1], "refused:limit")
        try reject(document([new(), tool(nest(18))])) // wrapper depth 21
        func nulls(_ n: Int) -> String { Array(repeating: "null", count: n).joined(separator: ",") }
        XCTAssertEqual(try decisions([new(), tool("[" + nulls(511) + "]")])[1], "admitted")
        XCTAssertEqual(try decisions([new(), tool("[" + nulls(512) + "]")])[1], "refused:limit")
        XCTAssertEqual(try decisions([new(), recall(nulls(512)), recall(nulls(513))])[1...2], ["found", "refused:limit"])
        XCTAssertEqual(try decisions([new(), tool("\"" + String(repeating: "x", count: 4089) + "\"")])[1], "admitted")
        XCTAssertEqual(try decisions([new(), tool("\"" + String(repeating: "x", count: 4090) + "\"")])[1], "refused:limit")
        XCTAssertEqual(try decisions([new(), reply(String(repeating: "x", count: 4096)),
                                   reply(String(repeating: "x", count: 4097))])[1...2], ["stop", "refused:stopped"])
        XCTAssertEqual(try decisions([new(), reply(String(repeating: "x", count: 4097))])[1], "refused:limit")
    }
    func testMalformedRecordsRejectAtomically() throws {
        let good = document([new(), tool("{\"private\":\"SECRET\"}")])
        let s = String(decoding: good, as: UTF8.self)
        var bad = [Data(), Data([0xff]), Data(good.dropLast()), Data((s + "{}").utf8),
            Data(s.replacingOccurrences(of: "\"provenance\":", with: "\"provenance\":\"caller-export\",\"\\u0070rovenance\":").utf8),
            document([new(), tool("{\"x\":1,\"\\u0078\":2}")]), document([new(), new()]),
            document([recall()]), document([]), document([new(), "{\"op\":\"unknown\"}"]),
            document([new(), "{\"op\":\"thinking\",\"units\":1,\"repair\":true}"]),
            document([new(), tool("\"\\uD800\"")]), document([new(), tool("\"unescaped\ncontrol\"")]),
            document([new(), tool("[true,]")]), document([new(), tool("{\"a\":1,}")]),
            document([new(), reply(String(repeating: "x", count: 8193))])]
        bad.append(Data(s.replacingOccurrences(of: "caller-export", with: "inferred").utf8))
        for data in bad { try reject(data) }
        try reject(good, args: ["--help"])
    }
    func testWrapperBytesRowsNodesAndStringBoundaries() throws {
        let base = document([new()])
        var exact = base; exact.append(Data(repeating: 32, count: 1024 * 1024 - base.count))
        _ = try rows(run(exact))
        exact.append(32); try reject(exact)
        _ = try rows(run(document([new()] + Array(repeating: thinking("0"), count: 1023))))
        try reject(document([new()] + Array(repeating: thinking("0"), count: 1024)))
        XCTAssertEqual(try decisions([new(), reply(String(repeating: "x", count: 8192))])[1], "refused:limit")
        // root + provenance + ops + newThink(4) + recall rows(3 + result count)
        // = 7 + 63*1027 + (3+825) = 65536 nodes, exactly.
        let full = recall(Array(repeating: "null", count: 1024).joined(separator: ","))
        let tail = recall(Array(repeating: "null", count: 825).joined(separator: ","))
        _ = try rows(run(document([new()] + Array(repeating: full, count: 63) + [tail])))
        let over = recall(Array(repeating: "null", count: 826).joined(separator: ","))
        try reject(document([new()] + Array(repeating: full, count: 63) + [over]))
    }
    func testCommittedFixtureTwiceByteIdenticalAndPayloadFree() throws {
        let fixture = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent().appendingPathComponent("Fixtures/recorded.json")
        let data = try Data(contentsOf: fixture)
        let a = try run(data), b = try run(data)
        let r = try rows(a)
        XCTAssertEqual(a.out, b.out)
        XCTAssertEqual(b.status, 0)
        XCTAssertTrue(b.err.isEmpty)
        XCTAssertEqual(r.count, 14)
        XCTAssertFalse(String(decoding: a.out, as: UTF8.self).contains("PRIVATE"))
        XCTAssertEqual(r[3]["decision"] as? String, "refused:duplicateTool")
        XCTAssertEqual(r[7]["decision"] as? String, "stop")
        XCTAssertEqual(r[8]["decision"] as? String, "refused:stopped")
    }
}
