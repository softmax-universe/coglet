import Foundation
import XCTest

final class CommandTests: XCTestCase {
    struct Run { let status: Int32; let out: Data; let err: Data }
    func run(_ data: Data) throws -> Run {
        // File redirection avoids pipe deadlocks for bounded multi-megabyte cases.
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
        // XCTest bundle executables are nested on macOS.
        if binary.lastPathComponent == "MacOS" {
            binary.deleteLastPathComponent(); binary.deleteLastPathComponent(); binary.deleteLastPathComponent()
        }
        process.executableURL = binary.appendingPathComponent("tool-deferral")
        process.standardInput = stdin; process.standardOutput = stdout; process.standardError = stderr
        try process.run(); process.waitUntilExit()
        XCTAssertEqual(try Data(contentsOf: input), data)
        return try Run(status: process.terminationStatus, out: Data(contentsOf: output), err: Data(contentsOf: error))
    }

    var fixtures: URL {
        URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().appendingPathComponent("Fixtures")
    }
    func fixture() throws -> [String: Any] {
        try XCTUnwrap(JSONSerialization.jsonObject(with: Data(contentsOf: fixtures.appendingPathComponent("recording.json"))) as? [String: Any])
    }
    func data(_ o: [String: Any]) throws -> Data {
        // Pretty printing also keeps physical lines below the command's cap.
        try JSONSerialization.data(withJSONObject: o, options: [.sortedKeys, .prettyPrinted, .withoutEscapingSlashes])
    }
    func result(_ o: [String: Any]) throws -> [String: Any] {
        let r = try run(data(o)); XCTAssertEqual(r.status, 0); XCTAssertTrue(r.err.isEmpty)
        return try XCTUnwrap(JSONSerialization.jsonObject(with: r.out) as? [String: Any])
    }
    func entries(_ o: [String: Any]) throws -> [[String: Any]] {
        let p = try XCTUnwrap(o["projection"] as? [String: Any])
        return try XCTUnwrap(p["entries"] as? [[String: Any]])
    }
    func refuse(_ d: Data, file: StaticString = #filePath, line: UInt = #line) throws {
        let r = try run(d)
        XCTAssertNotEqual(r.status, 0, file: file, line: line)
        XCTAssertTrue(r.out.isEmpty, file: file, line: line)
        XCTAssertEqual(r.err, Data("tool-deferral: refused\n".utf8), file: file, line: line)
    }
    func testExactFixtureDeterministicAndUnknownAccounting() throws {
        let d = try Data(contentsOf: fixtures.appendingPathComponent("recording.json"))
        let a = try run(d); XCTAssertEqual(a.status, 0); XCTAssertTrue(a.err.isEmpty)
        XCTAssertEqual(a.out, try run(d).out)
        XCTAssertEqual(a.out, try Data(contentsOf: fixtures.appendingPathComponent("expected.json")))
        let o = try result(fixture()); let e = try entries(o)
        XCTAssertEqual(e.map { $0["presentation"] as? String }, ["fullSchema", "namesOnly", "namesOnly"])
        XCTAssertEqual(e[0]["schemaBase64"] as? String, "eyJhIjoxfQo=")
        let l = try XCTUnwrap(o["ledger"] as? [String: Any])
        XCTAssertEqual(l["accountingBasis"] as? String, "caller_supplied_token_counts")
        XCTAssertTrue(l["measuredProviderSavings"] is NSNull)
        XCTAssertTrue(l["suppliedTokenOverheadSaved"] is NSNull)
        let rows = try XCTUnwrap(l["tools"] as? [[String: Any]])
        XCTAssertEqual(rows[1]["suppliedTokenOverheadSaved"] as? Int, -3)
        XCTAssertTrue(rows[2]["suppliedFullSchemaTokens"] is NSNull)
        XCTAssertTrue(rows[2]["suppliedPresentedTokens"] is NSNull)
        XCTAssertTrue(rows[2]["suppliedTokenOverheadSaved"] is NSNull)
    }
    func testIncompleteAbsentAndInsufficientHistoryKeepFullSchemas() throws {
        for mode in 0..<3 {
            var o = try fixture()
            if mode == 0 { o["history"] = NSNull() }
            else {
                var h = o["history"] as! [String: Any]
                if mode == 1 { h["complete"] = false }
                else { h["coverage"] = ["start": 10, "end": 15] }
                o["history"] = h
            }
            let e = try entries(result(o))
            XCTAssertTrue(e.allSatisfy { $0["presentation"] as? String == "fullSchema" })
            XCTAssertTrue(e.allSatisfy { $0["invocationCount"] is NSNull })
        }
    }
    func testRequestExpansionIsLocalAndSignedKnownTotal() throws {
        var o = try fixture(); o["requestedIDs"] = ["cold"]
        XCTAssertEqual(try entries(result(o))[1]["presentation"] as? String, "fullSchema")
        o["requestedIDs"] = []
        var c = o["catalog"] as! [String: Any]
        c["tools"] = Array((c["tools"] as! [[String: Any]]).prefix(2)); o["catalog"] = c
        let r = try result(o)
        XCTAssertEqual(try entries(r)[1]["presentation"] as? String, "namesOnly")
        XCTAssertEqual((r["ledger"] as? [String: Any])?["suppliedTokenOverheadSaved"] as? Int, -3)
    }
    func testStrictSyntaxTypesAndAtomicSDKRefusals() throws {
        let good = try data(fixture()); let s = String(decoding: good, as: UTF8.self)
        for d in [Data(), Data(good.dropLast()), good + Data("x".utf8), Data([0xff]),
                  Data("{\"revision\":7,\"\\u0072evision\":7}".utf8),
                  Data(s.replacingOccurrences(of: "\"revision\" : 7", with: "\"revision\" : 7.0").utf8),
                  Data(s.replacingOccurrences(of: "\"revision\" : 7", with: "\"revision\" : -1").utf8),
                  Data(s.replacingOccurrences(of: "\"revision\" : 7", with: "\"revision\" : 18446744073709551616").utf8)] {
            try refuse(d)
        }
        for mode in 0..<12 {
            var o = try fixture()
            switch mode {
            case 0: o["revision"] = 8
            case 1: o["requestedIDs"] = ["missing"]
            case 2: o["requestedIDs"] = ["cold", "cold"]
            case 3: o["extra"] = 0
            case 4: o.removeValue(forKey: "window")
            case 5: o["window"] = ["start": 20, "end": 20]
            case 6: o["window"] = ["start": 0, "end": 9_007_199_254_740_992 as UInt64]
            case 7: o["requestedIDs"] = true
            default:
                var h = o["history"] as! [String: Any]
                if mode == 8 { h["revision"] = 6 }
                if mode == 9 { h["complete"] = 1 }
                if mode == 10 { h["invocations"] = [["id":"e", "toolID":"used", "time":30]] }
                if mode == 11 { h["invocations"] = [["id":"e", "toolID":"used", "time":12], ["id":"f", "toolID":"used", "time":11]] }
                o["history"] = h
            }
            try refuse(data(o))
        }
    }
    func testInputAndLineByteBoundaries() throws {
        let good = try data(fixture())
        let cap = 4 * 1024 * 1024
        // Newlines are legal JSON whitespace, each independently bounded.
        let exact = good + Data(repeating: 10, count: cap - good.count)
        XCTAssertEqual(try run(exact).status, 0)
        try refuse(exact + Data([10]))
        XCTAssertEqual(try run(Data(repeating: 32, count: 131_072) + Data([10]) + good).status, 0)
        try refuse(Data(repeating: 32, count: 131_073) + Data([10]) + good)
    }
    func testCatalogHistoryAndSchemaLimits() throws {
        var o = try fixture(); var c = o["catalog"] as! [String: Any]
        let t: [String: Any] = ["id":"t", "schemaBase64": "eA==", "suppliedSchemaTokens":NSNull(), "suppliedNameTokens":NSNull()]
        c["tokenCountBasis"] = NSNull()
        c["tools"] = (0..<128).map { i -> [String: Any] in var x=t; x["id"]="t\(i)"; return x }
        o["catalog"]=c; o["history"]=NSNull()
        XCTAssertEqual(try entries(result(o)).count, 128)
        var ts = c["tools"] as! [[String: Any]]; var x=t; x["id"]="overflow"; ts.append(x)
        c["tools"]=ts; o["catalog"]=c; try refuse(data(o))
        for n in [65_536, 65_537] {
            var x=t; x["schemaBase64"]=Data(repeating: 255, count:n).base64EncodedString()
            c["tools"]=[x]; o["catalog"]=c
            if n == 65_536 { XCTAssertEqual(try run(data(o)).status, 0) } else { try refuse(data(o)) }
        }
        o = try fixture(); var h = o["history"] as! [String: Any]
        for n in [4096, 4097] {
            h["invocations"] = (0..<n).map { ["id":"e\($0)", "toolID":"used", "time":10] as [String: Any] }
            o["history"] = h
            if n == 4096 { XCTAssertEqual(try run(data(o)).status, 0) } else { try refuse(data(o)) }
        }
        for n in [1_000_000_000, 1_000_000_001, -1] {
            o = try fixture(); c = o["catalog"] as! [String: Any]; ts = c["tools"] as! [[String: Any]]
            ts[0]["suppliedSchemaTokens"] = n; c["tools"]=ts; o["catalog"]=c
            if n == 1_000_000_000 { XCTAssertEqual(try run(data(o)).status, 0) } else { try refuse(data(o)) }
        }
    }
}
