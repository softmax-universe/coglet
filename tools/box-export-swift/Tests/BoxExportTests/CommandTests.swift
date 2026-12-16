import Foundation
import XCTest

final class CommandTests: XCTestCase {
    private var root: URL {
        URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent()
    }
    private let fixture = #"{"record_id":"example-1","width":100,"height":80,"ground_truth":[0,0,10,10],"expected_request_id":"req","expected_question_id":"question","answer":{"status":"predicted","box":[0,0,5,10],"confidence_millionths":800000,"request_id":"req","question_id":"question"}}"#

    private func run(_ executable: URL, _ arguments: [String], input: Data? = nil) throws -> (Int32, Data, Data) {
        let process = Process()
        process.executableURL = executable
        process.arguments = arguments
        process.currentDirectoryURL = root
        let out = Pipe(), err = Pipe(), stdin = Pipe()
        process.standardOutput = out
        process.standardError = err
        if input != nil { process.standardInput = stdin }
        try process.run()
        if let input {
            try stdin.fileHandleForWriting.write(contentsOf: input)
            try stdin.fileHandleForWriting.close()
        }
        // Fixtures are small; the bounded-output limit test is a refusal (no stdout).
        let stdout = out.fileHandleForReading.readDataToEndOfFile()
        let stderr = err.fileHandleForReading.readDataToEndOfFile()
        process.waitUntilExit()
        return (process.terminationStatus, stdout, stderr)
    }

    private func command(_ bytes: Data) throws -> (Int32, Data, Data) {
        let url = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try bytes.write(to: url)
        defer { try? FileManager.default.removeItem(at: url) }
        // Darwin wraps tests in an .xctest bundle; Linux runs a bare binary.
        #if os(Linux)
        let directory = URL(fileURLWithPath: CommandLine.arguments[0]).deletingLastPathComponent()
        #else
        let directory = Bundle.main.bundleURL.deletingLastPathComponent()
        #endif
        let binary = directory.appendingPathComponent("box-export")
        let result = try run(binary, [url.path])
        XCTAssertEqual(try Data(contentsOf: url), bytes)
        return result
    }
    private func command(_ text: String) throws -> (Int32, Data, Data) {
        try command(Data(text.utf8))
    }
    private func refuse(_ text: String) throws {
        let result = try command(text)
        XCTAssertEqual(result.0, 2)
        XCTAssertEqual(result.1, Data())
        XCTAssertEqual(String(decoding: result.2, as: UTF8.self), "box-export: invalid input or output failure\n")
    }

    func testActualExportFeedsReporter() throws {
        let result = try command(fixture + "\n")
        XCTAssertEqual(result.0, 0)
        XCTAssertEqual(result.2, Data())
        let report = try run(URL(fileURLWithPath: "/usr/bin/env"), ["python3", "-B", "-m", "tools.offline",
            "decision", "box", "-", "--confidence-threshold-millionths", "800000",
            "--iou-threshold-millionths", "500000"], input: result.1)
        XCTAssertEqual(report.0, 0, String(decoding: report.2, as: UTF8.self))
        let json = try XCTUnwrap(JSONSerialization.jsonObject(with: report.1) as? [String: Any])
        let records = try XCTUnwrap(json["records"] as? [[String: Any]])
        let iou = try XCTUnwrap(records.first?["iou"] as? [String: Int])
        XCTAssertEqual(iou, ["numerator": 1, "denominator": 2])
    }

    func testConfidenceAndExplicitAbstentionPreserved() throws {
        for confidence in [0, 1, 800000, 1000000] {
            let result = try command(fixture.replacingOccurrences(of: "800000", with: String(confidence)))
            XCTAssertEqual(result.0, 0)
            let row = try XCTUnwrap(JSONSerialization.jsonObject(with: result.1) as? [String: Any])
            let prediction = try XCTUnwrap(row["prediction"] as? [String: Any])
            XCTAssertEqual(prediction["confidence_millionths"] as? Int, confidence)
            XCTAssertEqual(prediction["box"] as? [Int], [0, 0, 5, 10])
        }
        let prefix = fixture.components(separatedBy: "\"answer\":")[0]
        for answer in ["null", "{\"status\":\"abstained\"}"] {
            let result = try command(prefix + "\"answer\":" + answer + "}")
            XCTAssertEqual(result.0, 0)
            let row = try XCTUnwrap(JSONSerialization.jsonObject(with: result.1) as? [String: Any])
            if answer == "null" { XCTAssertTrue(row["prediction"] is NSNull) }
            else { XCTAssertEqual(row["prediction"] as? [String: String], ["status": "abstained"]) }
        }
    }

    func testWrongBindingAndGeometryRefuse() throws {
        for (old, new) in [("\"request_id\":\"req\"", "\"request_id\":\"wrong\""),
                           ("\"question_id\":\"question\"", "\"question_id\":\"wrong\""),
                           ("[0,0,5,10]", "[0,0,101,10]"), ("[0,0,5,10]", "[5,0,5,10]"),
                           ("[0,0,5,10]", "[-1,0,5,10]"), ("[0,0,10,10]", "[0,0,0,10]"),
                           ("800000", "1000001"), ("\"width\":100", "\"width\":1000001")] {
            try refuse(fixture.replacingOccurrences(of: old, with: new))
        }
    }

    func testDuplicateMissingAndUnknownFieldsRefuse() throws {
        for (old, new) in [("\"width\":100", "\"width\":100,\"width\":100"),
                           ("\"status\":\"predicted\"", "\"status\":\"predicted\",\"status\":\"predicted\""),
                           ("\"width\":100,", ""), ("\"width\":100", "\"width\":100,\"extra\":null"),
                           ("800000", "800000.0"), ("800000", "8e5"), ("800000", "true"),
                           ("800000", "\"800000\""), ("\"width\":100", "\"width\":0100"),
                           ("\"request_id\":\"req\",", ""),
                           ("\"question_id\":\"question\"", "\"question_id\":\"question\",\"extra\":null")] {
            try refuse(fixture.replacingOccurrences(of: old, with: new))
        }
        try refuse(fixture + "\n" + fixture)
    }

    func testMalformedTailPublishesNothing() throws {
        for tail in ["{", " ", "null", "{}", fixture + "junk"] { try refuse(fixture + "\n" + tail) }
    }

    func testInputBytesUnchanged() throws {
        let bytes = Data((fixture + "\r\n").utf8)
        let result = try command(bytes) // command compares file bytes after every subprocess.
        XCTAssertEqual(result.0, 0)
        let repeated = try command(bytes)
        XCTAssertEqual(result.1, repeated.1)
    }

    func testBoundsAndEncodingRefuse() throws {
        for value in ["", "\n", "\u{FEFF}" + fixture, String(repeating: " ", count: 16385),
                      String(repeating: "\n", count: 10001), String(repeating: " ", count: 4194305),
                      fixture.replacingOccurrences(of: "800000", with: "[[[[[[[[0]]]]]]]]"),
                      fixture.replacingOccurrences(of: "example-1", with: String(repeating: "x", count: 129))] {
            try refuse(value)
        }
        let result = try command(Data([0xff]))
        XCTAssertEqual(result.0, 2)
        XCTAssertEqual(result.1, Data())
    }
}
