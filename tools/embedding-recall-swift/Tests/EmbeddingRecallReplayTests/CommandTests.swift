import Foundation
import XCTest
#if canImport(Darwin)
import Darwin
#else
import Glibc
#endif

final class CommandTests: XCTestCase {
    private var package: URL {
        URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent()
    }
    private var executable: URL {
        var directory = URL(fileURLWithPath: CommandLine.arguments[0]).deletingLastPathComponent()
        if directory.pathExtension == "xctest" { directory.deleteLastPathComponent() }
        if directory.lastPathComponent == "MacOS" {
            directory.deleteLastPathComponent()
            directory.deleteLastPathComponent()
            directory.deleteLastPathComponent()
        }
        return directory.appendingPathComponent("embedding-recall")
    }
    private func runPath(_ path: String, arguments: [String]? = nil) throws -> (Int32, Data, Data) {
        let task = Process()
        task.executableURL = executable
        task.arguments = arguments ?? [path]
        let out = Pipe(), err = Pipe()
        task.standardOutput = out
        task.standardError = err
        try task.run()
        let stdout = out.fileHandleForReading.readDataToEndOfFile()
        let stderr = err.fileHandleForReading.readDataToEndOfFile()
        task.waitUntilExit()
        return (task.terminationStatus, stdout, stderr)
    }
    private func run(_ data: Data) throws -> (Int32, Data, Data) {
        let file = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: file) }
        try data.write(to: file)
        return try runPath(file.path)
    }
    private func fixture(_ name: String = "ranking.json") throws -> Data {
        try Data(contentsOf: package.appendingPathComponent("Fixtures/" + name))
    }
    private func document(_ rows: [[String: Any]], limit: Int = 8, baseline: Double = 0.25) throws -> Data {
        try JSONSerialization.data(withJSONObject: ["provenance": "synthetic-test", "query": [
            "vector": [1, 0], "baselineSimilarity": baseline, "embeddingWeight": 2, "limit": limit],
            "records": rows], options: [.sortedKeys])
    }
    private func row(_ id: String, _ vector: [Double] = [1, 0], base: Double = 0, weight: Double = 1) -> [String: Any] {
        ["id": id, "vector": vector, "baseScore": base, "weight": weight]
    }
    private func refused(_ data: Data, file: StaticString = #filePath, line: UInt = #line) throws {
        let result = try run(data)
        XCTAssertNotEqual(result.0, 0, file: file, line: line)
        XCTAssertEqual(result.1, Data(), file: file, line: line)
        XCTAssertEqual(String(decoding: result.2, as: UTF8.self),
                       "embedding-recall: invalid input or output failure\n", file: file, line: line)
    }

    func testCommittedHandComputedRankingAndRepeat() throws {
        let input = try fixture()
        let first = try run(input), second = try run(input)
        XCTAssertEqual(first.0, 0)
        XCTAssertEqual(first.2, Data())
        XCTAssertEqual(first.1, try fixture("ranking.expected.json"))
        XCTAssertEqual(first.1, second.1)
        // aligned: (0 + (1 - .25) * 2) * 2 = 3;
        // lexical: (2 + 0) * 1 = 2; plain: 1.5; opposite/baseline: 0.
    }
    func testRawUTF8TiesAndPermutation() throws {
        let ids = ["é", "z", "e\u{301}", "a"]
        let rows = ids.map { row($0) }
        let first = try run(document(rows))
        XCTAssertEqual(first.0, 0)
        let hits = try XCTUnwrap(JSONSerialization.jsonObject(with: first.1) as? [[String: Any]])
        let actual = hits.compactMap { $0["id"] as? String }.map { Array($0.utf8) }
        XCTAssertEqual(actual, ["a", "e\u{301}", "z", "é"].map { Array($0.utf8) })
        XCTAssertEqual(first.1, try run(document(Array(rows.reversed()))).1)
        XCTAssertEqual(first.1, try run(document(Array(rows[1...] + rows.prefix(1)))).1)
    }
    func testBaselineAndEmptySelection() throws {
        XCTAssertEqual(try run(document([row("at", [1, 0])], baseline: 1)).1, Data("[]\n".utf8))
        XCTAssertEqual(try run(document([], limit: 0)).1, Data("[]\n".utf8))
    }
    func testSDKRefusesAllRecordsEvenUnselected() throws {
        for rows in [
            [row("valid"), row("zero", [0, 0], weight: 0)],
            [row("valid"), row("dimension", [1])],
            [row("same"), row("same")],
            [row("bad\n")], [row("")], [row(String(repeating: "x", count: 129))],
            [row("negative", base: -1)], [row("weight", weight: 101)]
        ] { try refused(document(rows, limit: 0)) }
        try refused(document([row("a")], limit: 9))
        try refused(document([row("a")], baseline: 1.01))
        try refused(document((0...2048).map { row("r\($0)") }))
    }
    func testStrictTransportAndAtomicRefusal() throws {
        let good = String(decoding: try fixture(), as: UTF8.self)
        let invalid: [String] = [
            "", "{}", good + "{}", String(good.dropLast(2)), good + "\u{0}",
            good.replacingOccurrences(of: "\"provenance\":", with: "\"provenance\":\"other\",\"provenance\":"),
            good.replacingOccurrences(of: "\"provenance\":", with: "\"provenance\":\"other\",\"provenanc\\u0065\":"),
            good.replacingOccurrences(of: "\"limit\":8", with: "\"limit\":true"),
            good.replacingOccurrences(of: "\"limit\":8", with: "\"limit\":8.0"),
            good.replacingOccurrences(of: "\"limit\":8", with: "\"limit\":08"),
            good.replacingOccurrences(of: "\"limit\":8", with: "\"limit\":1e999"),
            good.replacingOccurrences(of: "\"limit\":8", with: "\"limit\":null"),
            good.replacingOccurrences(of: "\"limit\":8", with: "\"extra\":0,\"limit\":8"),
            good.replacingOccurrences(of: "synthetic-hand-computed", with: "\\uD800"),
            good.replacingOccurrences(of: "synthetic-hand-computed", with: " "),
            "[" + String(repeating: "[", count: 20) + "0" + String(repeating: "]", count: 21),
            String(repeating: " ", count: 4 * 1024 * 1024 + 1),
            "[" + Array(repeating: "0", count: 262_145).joined(separator: ",") + "]"
        ]
        for input in invalid { try refused(Data(input.utf8)) }
        try refused(Data([0xEF, 0xBB, 0xBF]) + Data(good.utf8))
        try refused(Data(good.utf8) + Data([0xFF]))
        try refused(Data(good.replacingOccurrences(of: "\"vector\":[1,0]", with: "\"vector\":[1e999,0]").utf8))
        try refused(Data(good.replacingOccurrences(of: "\"vector\":[1,0]", with: "\"vector\":[]").utf8))
        try refused(document([row("wide", Array(repeating: 1, count: 4097))]))
    }
    func testFileAndUsageRefusals() throws {
        for path in ["/dev/null", package.path, package.appendingPathComponent("missing").path] {
            let result = try runPath(path)
            XCTAssertNotEqual(result.0, 0)
            XCTAssertEqual(result.1, Data())
        }
        for args in [[], ["a", "b"], ["--help"]] {
            let result = try runPath("", arguments: args)
            XCTAssertNotEqual(result.0, 0)
            XCTAssertEqual(result.1, Data())
        }
        let fifo = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        XCTAssertEqual(mkfifo(fifo.path, 0o600), 0)
        defer { try? FileManager.default.removeItem(at: fifo) }
        let result = try runPath(fifo.path)
        XCTAssertNotEqual(result.0, 0)
        XCTAssertEqual(result.1, Data())
    }
}
