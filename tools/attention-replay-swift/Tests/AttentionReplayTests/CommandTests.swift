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
        process.executableURL = binary.appendingPathComponent("attention-replay")
        process.standardInput = stdin; process.standardOutput = stdout; process.standardError = stderr
        try process.run(); process.waitUntilExit()
        return try Run(status: process.terminationStatus, out: Data(contentsOf: output), err: Data(contentsOf: error))
    }
    func fragment(_ text: String) -> [String: Any] { ["text": text, "tokens": text.utf8.count] }
    func event(_ text: String, _ at: UInt64 = 0, completed: Bool = true) -> [String: Any] {
        ["op": "event", "at": at, "fragment": fragment(text), "completed": completed]
    }
    func begin(_ at: UInt64 = 0) -> [String: Any] { ["op": "begin", "at": at] }
    func note(_ text: String, _ generation: UInt64 = 1, _ at: UInt64 = 0) -> [String: Any] {
        ["op": "note", "at": at, "generation": generation, "fragment": fragment(text)]
    }
    func prompt(_ at: UInt64 = 0) -> [String: Any] { ["op": "prompt", "at": at] }
    func ack(_ old: UInt64 = 1, _ replacement: UInt64 = 2, _ at: UInt64 = 0) -> [String: Any] {
        ["op": "acknowledge", "at": at, "evictedGeneration": old, "replacementGeneration": replacement]
    }
    func document(_ ops: [[String: Any]], notes: Int = 3, system: String = "S\n", presence: String = "P\n") throws -> Data {
        try JSONSerialization.data(withJSONObject: [
            "system": fragment(system), "presence": fragment(presence),
            "limits": ["recentMicroseconds": 24_000_000, "recentBytes": 512,
                       "recentTokens": 512, "recentMax": 24, "notesMax": notes,
                       "noteBytes": 64, "noteTokens": 64], "operations": ops
        ], options: [.sortedKeys])
    }
    func rows(_ run: Run, file: StaticString = #filePath, line: UInt = #line) throws -> [[String: Any]] {
        XCTAssertEqual(run.status, 0, file: file, line: line)
        XCTAssertTrue(run.err.isEmpty, file: file, line: line)
        return try run.out.split(separator: 10).map {
            try XCTUnwrap(JSONSerialization.jsonObject(with: Data($0)) as? [String: Any])
        }
    }
    func text(_ row: [String: Any]) -> String? { (row["prompt"] as? [String: Any])?["text"] as? String }
    func testCommandLateNotePreservesNewEvents() throws {
        let data = try document([event("A"), begin(), event("B"), note("N"), prompt()])
        let a = try run(data)
        let r = try rows(a)
        XCTAssertEqual(text(r[1]), "A")
        XCTAssertEqual(r[1]["first"] as? Int, 1)
        XCTAssertEqual(r[1]["through"] as? Int, 1)
        XCTAssertEqual(text(r[4]), "S\nP\nNB")
        XCTAssertEqual(r[4]["recentSequences"] as? [Int], [2])
        XCTAssertEqual(try run(data).out, a.out)
    }
    func testCommandPendingEvictionNeedsRecordedAcknowledgment() throws {
        let ops = [event("A"), begin(), note("old"), event("B"), begin(), note("new", 2),
                   prompt(), event("C"), prompt(), ack(), prompt()]
        let r = try rows(run(document(ops, notes: 1)))
        XCTAssertEqual(r[5]["kind"] as? String, "awaitingAcknowledgment")
        XCTAssertNotNil(r[6]["eviction"])
        XCTAssertEqual(text(r[6]), "S\nP\noldB")
        XCTAssertEqual(text(r[8]), "S\nP\noldBC")
        XCTAssertNil(r[10]["eviction"])
        XCTAssertEqual(text(r[10]), "S\nP\nnewC")
        XCTAssertEqual(r[10]["recentSequences"] as? [Int], [3])
    }
    func testCommandTwoHourReplayBounded() throws {
        var ops: [[String: Any]] = []
        var generation: UInt64 = 0
        for second in 0..<7200 {
            let at = UInt64(second) * 1_000_000
            ops.append(event("voice\n", at))
            if second % 12 == 0 {
                generation += 1
                ops += [begin(at), event("during\n", at + 1), note("goal\n", generation, at + 2)]
                if generation > 3 { ops.append(ack(generation - 3, generation, at + 3)) }
            }
            ops.append(prompt(at + 4))
        }
        let data = try document(ops)
        let result = try run(data)
        let r = try rows(result)
        XCTAssertEqual(r.count, ops.count + 1)
        XCTAssertEqual(r.last?["at"] as? UInt64, 7_199_000_004)
        for row in r where row["kind"] as? String == "prompt" {
            let p = try XCTUnwrap(row["prompt"] as? [String: Any])
            XCTAssertLessThanOrEqual(try XCTUnwrap((p["text"] as? String)?.utf8.count), 4 + 3 * 64 + 512)
            XCTAssertLessThanOrEqual(try XCTUnwrap(p["tokens"] as? Int), 4 + 3 * 64 + 512)
            XCTAssertLessThanOrEqual(try XCTUnwrap(row["notes"] as? [Any]).count, 3)
            XCTAssertLessThanOrEqual(try XCTUnwrap(row["recentSequences"] as? [Any]).count, 24)
        }
        XCTAssertLessThanOrEqual(result.out.count, 16 * 1024 * 1024)
        XCTAssertEqual(try run(data).out, result.out)
    }
    func testCommandRefusalIsAtomic() throws {
        let good = try document([event("PRIVATE"), prompt()])
        let s = String(decoding: good, as: UTF8.self)
        var bad = try [
            document([event("PRIVATE"), begin(), note("stale", 99)]),
            document([event("PRIVATE", 2), prompt(1)]),
            document([event("A"), begin(), note("old"), event("B"), begin(), note("new", 2), ack(99)], notes: 1),
            document([event(String(repeating: "x", count: 8193))])
        ]
        bad += [
            Data((s + " garbage PRIVATE").utf8),
            Data(s.replacingOccurrences(of: "\"at\":0", with: "\"at\":0,\"\\u0061t\":0").utf8),
            Data(s.replacingOccurrences(of: "\"at\":0", with: "\"at\":18446744073709551616").utf8),
            Data(s.replacingOccurrences(of: "\"at\":0", with: "\"at\":-1").utf8),
            Data(s.replacingOccurrences(of: "\"at\":0", with: "\"at\":1.0").utf8),
            Data(s.replacingOccurrences(of: "true", with: "t rue").utf8),
            Data(repeating: 32, count: 4 * 1024 * 1024 + 1),
            try document(Array(repeating: prompt(), count: 20_001)),
            Data("{\"x\": [[[[[[[[[[]]]]]]]]]]}".utf8),
            Data([0xff])
        ]
        for data in bad {
            let before = data
            let r = try run(data)
            XCTAssertNotEqual(r.status, 0)
            XCTAssertTrue(r.out.isEmpty)
            XCTAssertEqual(r.err, Data("attention-replay: refused\n".utf8))
            XCTAssertEqual(data, before)
        }
        // Output cap: small input, many maximum-sized exact prompt checkpoints.
        let overflowing = try document(Array(repeating: prompt(), count: 2200),
                                       system: String(repeating: "x", count: 8192))
        let overflow = try run(overflowing)
        XCTAssertNotEqual(overflow.status, 0)
        XCTAssertTrue(overflow.out.isEmpty)
        XCTAssertEqual(overflow.err, Data("attention-replay: refused\n".utf8))
        // Exact uint64 max is valid, not rounded through Double/NSNumber.
        let maxRows = try rows(run(document([prompt(UInt64.max)])))
        XCTAssertEqual(maxRows[0]["at"] as? UInt64, UInt64.max)
    }
    func testCommandPreservesExactPromptBytes() throws {
        let system = "\r\n e\u{301}\t"
        let presence = "é\u{0}😀"
        let eventText = "\"\\/\n末尾  "
        let r = try rows(run(document([event(eventText), prompt()], system: system, presence: presence)))
        XCTAssertEqual(Array(try XCTUnwrap(text(r[1])).utf8), Array((system + presence + eventText).utf8))
        let p = try XCTUnwrap(r[1]["prompt"] as? [String: Any])
        XCTAssertEqual(p["tokens"] as? Int, (system + presence + eventText).utf8.count)
    }
}
