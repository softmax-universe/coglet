import Foundation
import XCTest

final class CommandTests: XCTestCase {
    private func observation(_ id: String, _ value: String = "hall", verified: Bool = false) -> [String: Any] {
        var o: [String: Any] = ["id": id, "entity": "device:7", "predicate": "location",
                                "value": value, "source": "caller:export", "observed_at": 10]
        if verified { o["verified"] = ["check": "location-check", "expected": "pass"] }
        return o
    }
    private func batch(_ observations: [[String: Any]] = [], edges: [[String: Any]] = [],
                       results: [[String: Any]] = []) -> [String: Any] {
        ["observations": observations, "edges": edges, "cash_out": results]
    }
    private func input(initial: [[String: Any]] = [], transactions: [[String: Any]] = [],
                       queries: [[String: Any]] = []) throws -> Data {
        try JSONSerialization.data(withJSONObject: ["version": 1,
            "initial": ["version": 1, "batches": initial], "transactions": transactions, "queries": queries], options: [.sortedKeys])
    }
    private func command(_ bytes: Data, stdin: Bool = false) throws -> (Int32, Data, [String: Any]) {
        // SwiftPM builds the executable dependency next to the test bundle on
        // Linux and in its parent directory on Darwin.
        let test = URL(fileURLWithPath: CommandLine.arguments[0])
        var dir = test.deletingLastPathComponent()
        // Darwin: .xctest/Contents/MacOS/test; Linux: debug/test.xctest.
        var candidates: [URL] = []
        for _ in 0..<4 {
            candidates.append(dir.appendingPathComponent("belief-replay"))
            dir.deleteLastPathComponent()
        }
        let executable = try XCTUnwrap(candidates.first { FileManager.default.isExecutableFile(atPath: $0.path) })
        let temp = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString, isDirectory: true)
        try FileManager.default.createDirectory(at: temp, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: temp) }
        let source = temp.appendingPathComponent("export.json")
        let output = temp.appendingPathComponent("report.json")
        try bytes.write(to: source)
        XCTAssertTrue(FileManager.default.createFile(atPath: output.path, contents: nil))
        let out = try FileHandle(forWritingTo: output)
        let process = Process()
        process.executableURL = executable
        process.arguments = [stdin ? "-" : source.path]
        let sourceHandle = try FileHandle(forReadingFrom: source)
        if stdin { process.standardInput = sourceHandle }
        process.standardOutput = out
        process.standardError = FileHandle.nullDevice
        try process.run(); process.waitUntilExit()
        try out.close(); try sourceHandle.close()
        let data = try Data(contentsOf: output)
        let obj = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
        // Command has no output/persistence effects beside stdout.
        XCTAssertEqual(try Data(contentsOf: source), bytes)
        XCTAssertEqual(Set(try FileManager.default.contentsOfDirectory(atPath: temp.path)), ["export.json", "report.json"])
        return (process.terminationStatus, data, obj)
    }
    private func reports(_ result: [String: Any]) throws -> [[String: Any]] {
        try XCTUnwrap(result["transactions"] as? [[String: Any]])
    }
    private func canonical(_ value: Any) throws -> Data {
        try JSONSerialization.data(withJSONObject: value, options: [.sortedKeys])
    }

    func testSuccessfulMultiOperationTransactionAndStableRepeatOutput() throws {
        let edge: [String: Any] = ["from": "b", "to": "a", "relation": "Supersedes", "effective_at": 20]
        let data = try input(initial: [batch([observation("a", "kitchen", verified: true)],
            results: [["claim": "a", "check": "location-check", "result": "pass"]])],
            transactions: [batch([observation("b")], edges: [edge])],
            queries: [["entity": "device:7", "predicate": "location", "at": 20]])
        let (status, bytes, report) = try command(data)
        XCTAssertEqual(status, 0)
        XCTAssertEqual(try command(data, stdin: true).1, bytes)
        let tx = try reports(report)
        XCTAssertEqual(tx[0]["status"] as? String, "accepted")
        let resolutions = try XCTUnwrap(report["resolutions"] as? [[String: Any]])
        XCTAssertEqual(resolutions[0]["kind"] as? String, "belief")
        let observations = try XCTUnwrap(resolutions[0]["observations"] as? [[String: Any]])
        XCTAssertEqual(observations.map { $0["id"] as? String }, ["b"])
        let snapshot = try XCTUnwrap(report["snapshot"] as? [String: Any])
        XCTAssertEqual((snapshot["batches"] as? [Any])?.count, 2)
    }

    func testStaleCashOutAndDuplicateCauseFullAtomicRefusalThenContinue() throws {
        let seed = batch([observation("a", verified: true)],
                         results: [["claim": "a", "check": "location-check", "result": "pass"]])
        let goodResult = [["claim": "a", "check": "location-check", "result": "pass"]]
        let data = try input(initial: [seed], transactions: [
            batch([observation("b")], results: [["claim": "a", "check": "location-check", "result": "stale"]]),
            batch([observation("b"), observation("a")], results: goodResult),
            batch([observation("b")], results: goodResult)
        ])
        let (status, _, report) = try command(data)
        XCTAssertEqual(status, 0)
        let tx = try reports(report)
        XCTAssertEqual(tx.compactMap { $0["status"] as? String }, ["refused", "refused", "accepted"])
        XCTAssertEqual((tx[0]["refusal"] as? [String: Any])?["kind"] as? String, "cash_out_failed")
        XCTAssertEqual((tx[1]["refusal"] as? [String: Any])?["kind"] as? String, "duplicate")
        let expected: [String: Any] = ["version": 1, "batches": [seed]]
        XCTAssertEqual(try canonical(tx[0]["snapshot"] as Any), try canonical(expected))
        XCTAssertEqual(try canonical(tx[1]["snapshot"] as Any), try canonical(expected))
    }

    func testTypedAbstentionAndConflictPreserveBothSources() throws {
        let data = try input(transactions: [batch([observation("b"), observation("a", "kitchen")])], queries: [
            ["entity": NSNull(), "predicate": "location", "at": 20],
            ["entity": "missing", "predicate": "location", "at": 20],
            ["entity": "device:7", "predicate": "location", "at": 20]
        ])
        let (status, _, report) = try command(data)
        XCTAssertEqual(status, 0)
        let resolutions = try XCTUnwrap(report["resolutions"] as? [[String: Any]])
        XCTAssertEqual(resolutions.compactMap { $0["kind"] as? String }, ["identity_required", "no_evidence", "conflict"])
        XCTAssertEqual(resolutions[2]["candidates"] as? [String], ["a", "b"])
        XCTAssertEqual(try reports(report)[0]["status"] as? String, "accepted")
    }

    func testMalformedUnknownDuplicateAndOversizedInputsNeverReplay() throws {
        let valid = try input()
        var unknown = try XCTUnwrap(JSONSerialization.jsonObject(with: valid) as? [String: Any])
        unknown["execute"] = "no"
        let malformed: [Data] = [Data("{".utf8), Data("[]".utf8),
            try JSONSerialization.data(withJSONObject: unknown),
            Data("{\"version\":1,\"ver\\u0073ion\":1,\"initial\":{\"version\":1,\"batches\":[]},\"transactions\":[],\"queries\":[]}".utf8),
            Data(String(repeating: "[", count: 30).utf8)]
        for data in malformed {
            let (status, _, report) = try command(data)
            XCTAssertEqual(status, 2)
            XCTAssertEqual((report["error"] as? [String: Any])?["kind"] as? String, "malformed_input")
            XCTAssertNil(report["snapshot"])
        }
        let (status, _, report) = try command(Data(repeating: 32, count: 2 * 1024 * 1024 + 1))
        XCTAssertEqual(status, 2)
        XCTAssertEqual((report["error"] as? [String: Any])?["kind"] as? String, "input_limit")
        let tooMany = try input(transactions: Array(repeating: batch(), count: 129))
        XCTAssertEqual(try command(tooMany).0, 2)
    }

    func testInitialExportNumericTokensAreNotNormalizedBeforeReload() throws {
        let valid = try input(initial: [batch([observation("a")])])
        let text = try XCTUnwrap(String(data: valid, encoding: .utf8))
        for token in ["10.0", "1e1", "-0", "true", "18446744073709551616"] {
            let changed = text.replacingOccurrences(of: "\"observed_at\":10", with: "\"observed_at\":\(token)")
            XCTAssertNotEqual(changed, text)
            let result = try command(Data(changed.utf8))
            XCTAssertEqual(result.0, 2, token)
            XCTAssertEqual((result.2["error"] as? [String: Any])?["kind"] as? String, "malformed_input", token)
            XCTAssertNil(result.2["snapshot"])
        }
    }

    func testInvalidInitialExportAndMissingCashOutAreTypedRefusals() throws {
        let invalid = try input(initial: [batch([observation("a", verified: true)])])
        let initial = try command(invalid)
        XCTAssertEqual(initial.0, 2)
        XCTAssertEqual((initial.2["error"] as? [String: Any])?["kind"] as? String, "initial_state_refused")
        let proposal = try command(input(transactions: [batch([observation("a", verified: true)])]))
        XCTAssertEqual(proposal.0, 0)
        let tx = try reports(proposal.2)
        XCTAssertEqual((tx[0]["refusal"] as? [String: Any])?["kind"] as? String, "cash_out_required")
        XCTAssertEqual(try canonical(tx[0]["snapshot"] as Any), try canonical(["version": 1, "batches": []] as [String: Any]))
    }
}
