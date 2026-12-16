import XCTest
import Foundation

final class CommandTests: XCTestCase {
    private func record(_ sequence: String, _ state: String = "\"a\"", reader: String = "r", thing: String = "t") -> String {
        "{\"reader\":\"\(reader)\",\"thing\":\"\(thing)\",\"state\":\(state),\"sequence\":\(sequence)}\n"
    }
    private func command(_ data: Data) throws -> (Int32, Data) {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let input = directory.appendingPathComponent("input.jsonl")
        let output = directory.appendingPathComponent("output.json")
        try data.write(to: input)
        _ = FileManager.default.createFile(atPath: output.path, contents: nil)
        let handle = try FileHandle(forWritingTo: output)
        let process = Process()
        // SwiftPM builds the executable dependency alongside the test runner.
        var bin = URL(fileURLWithPath: CommandLine.arguments[0]).deletingLastPathComponent()
        if bin.pathExtension == "xctest" { bin.deleteLastPathComponent() }
        #if os(macOS)
        if bin.lastPathComponent == "MacOS" {
            bin = bin.deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        }
        #endif
        process.executableURL = bin.appendingPathComponent("LastSeenReplay")
        process.arguments = [input.path]
        process.standardOutput = handle
        process.standardError = FileHandle.nullDevice
        try process.run(); process.waitUntilExit(); try handle.close()
        return (process.terminationStatus, try Data(contentsOf: output))
    }
    private func success(_ input: String) throws -> [String: Any] {
        let (status, output) = try command(Data(input.utf8))
        XCTAssertEqual(status, 0)
        return try XCTUnwrap(JSONSerialization.jsonObject(with: output) as? [String: Any])
    }
    private func refusal(_ data: Data, file: StaticString = #filePath, line: UInt = #line) throws {
        let (status, output) = try command(data)
        XCTAssertNotEqual(status, 0, file: file, line: line)
        XCTAssertTrue(output.isEmpty, "no success-shaped partial output", file: file, line: line)
    }
    func testOnceOnlyAndReappearanceAndReaderIsolation() throws {
        let input = record("0") + record("1") + record("2", "\"b\"")
            + record("3", "\"b\"") + record("4", "null") + record("5", "null")
            + record("6", "\"c\"") + record("7", "\"other\"", reader: "s")
        let result = try success(input)
        let changes = try XCTUnwrap(result["changes"] as? [[String: Any]])
        XCTAssertEqual(changes.count, 2)
        XCTAssertEqual(changes[0]["was"] as? String, "a")
        XCTAssertEqual(changes[0]["now"] as? String, "b")
        XCTAssertEqual(changes[0]["sequence"] as? Int, 2)
        XCTAssertEqual(changes[1]["was"] as? String, "b")
        XCTAssertTrue(changes[1]["now"] is NSNull)
        let entries = try XCTUnwrap(result["entries"] as? [[String: Any]])
        XCTAssertEqual(entries.count, 2)
        XCTAssertEqual(entries[0]["state"] as? String, "c")
        XCTAssertEqual(entries[1]["state"] as? String, "other")
        XCTAssertEqual(try command(Data(input.utf8)).1, try command(Data(input.utf8)).1)
    }
    func testSilentBaselineEmptyAndUnknownAbsence() throws {
        let result = try success(record("0", "null") + record("1", "\"\"") + record("2", "\"\""))
        XCTAssertEqual((result["changes"] as? [Any])?.count, 0)
        XCTAssertEqual((result["entries"] as? [[String: Any]])?.first?["state"] as? String, "")
    }
    func testGlobalEqualAndStaleSequenceIncludingAbsence() throws {
        for suffix in [record("3"), record("2"), record("3", reader: "other")] {
            try refusal(Data((record("3", "null") + suffix).utf8))
        }
        let max = "18446744073709551615"
        let result = try success(record(max))
        XCTAssertEqual((result["entries"] as? [Any])?.count, 1)
        try refusal(Data((record(max) + record(max)).utf8))
    }
    func testUTF8ByteBoundariesAndExactMatching() throws {
        _ = try success(record("0", "\"" + String(repeating: "é", count: 1024) + "\"", reader: String(repeating: "é", count: 64)))
        try refusal(Data(record("0", reader: String(repeating: "é", count: 65)).utf8))
        try refusal(Data(record("0", thing: String(repeating: "a", count: 129)).utf8))
        try refusal(Data(record("0", "\"" + String(repeating: "é", count: 1025) + "\"").utf8))
        let result = try success(record("0", reader: "é") + record("1", reader: "e\u{301}"))
        XCTAssertEqual((result["entries"] as? [Any])?.count, 2)
    }
    func testRowsInclusiveCapacityAndDisappearanceFreesRow() throws {
        let full = (0..<4096).map { record(String($0), thing: String($0)) }.joined()
        XCTAssertEqual((try success(full)["entries"] as? [Any])?.count, 4096)
        try refusal(Data((full + record("4096", thing: "new")).utf8))
        let freed = full + record("4096", "null", thing: "0") + record("4097", thing: "new")
        XCTAssertEqual((try success(freed)["entries"] as? [Any])?.count, 4096)
    }
    func testFileLineRecordAndOutputCaps() throws {
        let records = (0..<8192).map { record(String($0), "null") }.joined()
        _ = try success(records)
        try refusal(Data((records + record("8192", "null")).utf8))
        let base = record("0")
        let padded = String(base.dropLast()) + String(repeating: " ", count: 16384 - base.utf8.count + 1) + "\n"
        _ = try success(padded)
        try refusal(Data((String(padded.dropLast()) + " \n").utf8))
        // Exact file cap with legal whitespace, each line below its cap.
        var exact = (0..<64).map { n -> String in
            let line = record(String(n), "null")
            return String(line.dropLast()) + String(repeating: " ", count: 16384 - line.utf8.count) + "\n"
        }.joined()
        XCTAssertEqual(exact.utf8.count, 1_048_576)
        _ = try success(exact)
        exact.append("\n")
        try refusal(Data(exact.utf8))
        let outputHeavy = (0..<400).map { n in
            record(String(n), "\"" + String(repeating: n % 2 == 0 ? "a" : "b", count: 2048) + "\"")
        }.joined()
        try refusal(Data(outputHeavy.utf8))
    }
    func testMalformedAndTruncatedRecordingsNeverPublish() throws {
        let good = record("0")
        let invalid = ["", "\n", String(good.dropLast()), "{}\n", "[]\n",
            good.replacingOccurrences(of: "\"state\":\"a\"", with: "\"state\":false"),
            good.replacingOccurrences(of: "\"reader\":\"r\"", with: "\"reader\":\"\""),
            good.replacingOccurrences(of: "\"thing\":\"t\"", with: "\"thing\":null"),
            good.replacingOccurrences(of: "\"state\":\"a\",", with: ""),
            good.replacingOccurrences(of: "\"thing\"", with: "\"reader\""),
            good.replacingOccurrences(of: "\"thing\"", with: "\"unknown\""),
            good.replacingOccurrences(of: "\"a\"", with: "\"\\uD800\""),
            good.replacingOccurrences(of: "\"a\"", with: "\"\\uDC00\""),
            good.replacingOccurrences(of: "\"a\"", with: "\"\\x41\""),
            good + "{\"reader\":", good + "garbage\n"]
        for text in invalid { try refusal(Data(text.utf8)) }
        for number in ["true", "null", "\"1\"", "1.0", "1e0", "-1", "+1", "01", "18446744073709551616"] {
            try refusal(Data(record(number).utf8))
        }
        try refusal(Data(good.utf8) + Data([0xFF, 10]))
        try refusal(Data(record("1", "\"raw\u{01}\"").utf8))
    }
    func testEscapesCRLFAndKeyOrder() throws {
        let text = "{\"sequence\":0,\"state\":\"\\uD83D\\uDE00\\n\\t\\\"\\\\\\/\",\"thing\":\"x\",\"reader\":\"r\"}\r\n"
        let result = try success(text)
        let entries = try XCTUnwrap(result["entries"] as? [[String: Any]])
        XCTAssertEqual(entries[0]["state"] as? String, "😀\n\t\"\\/")
    }
}
