import Foundation
import XCTest
import CogletSurface
@testable import CogletPlan

final class CommandTests: XCTestCase {
    private let template: [String: Any] = [
        "identity": "planner e\u{301}", "instructions": "Standing\r\n\tquotes: \" / \\ café",
        "kit": ["used", "idle"], "reply_schema": ["z": 1, "a": "e\u{301}"]
    ]
    private let tail: [String: Any] = ["observations": ["tick": 2], "events": [], "goals": [], "program": NSNull()]
    private let schema = " \n{ \"type\": \"object\", \"description\": \"e\u{301} café\" }\t\r\n"

    private func encoded(_ value: Any) throws -> Data {
        try JSONSerialization.data(withJSONObject: value, options: [.sortedKeys, .fragmentsAllowed])
    }
    private func fixture(_ body: (URL, [String]) throws -> Void) throws {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        try encoded(template).write(to: dir.appendingPathComponent("template.json"))
        try encoded(tail).write(to: dir.appendingPathComponent("tail.json"))
        try body(dir, ["--template", dir.appendingPathComponent("template.json").path,
                       "--tail", dir.appendingPathComponent("tail.json").path])
    }
    private func config(complete: Bool = true, requested: [String] = []) -> [String: Any] {
        ["revision": 7, "logical_time": 10, "window": ["start": 0, "end": 10],
         "tools": [["id": "used", "schema": "{\"used\":true}"], ["id": "idle", "schema": schema]],
         "history": ["revision": 7, "coverage": ["start": 0, "end": 10], "complete": complete,
                     "invocations": [["id": "call-1", "tool_id": "used", "time": 1]]],
         "requested_ids": requested]
    }
    private func catalogArgs(_ dir: URL, _ args: [String], _ value: [String: Any]) throws -> [String] {
        let path = dir.appendingPathComponent("catalog.json")
        try encoded(value).write(to: path)
        return args + ["--catalog-config", path.path]
    }
    private func envelope(_ args: [String]) throws -> [String: String] {
        try XCTUnwrap(JSONSerialization.jsonObject(with: Command.compile(args)) as? [String: String])
    }
    private func entries(_ args: [String]) throws -> [[String: Any]] {
        let out = try envelope(args)
        let user = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(out["user"]!.utf8)) as? [String: Any])
        let obs = try XCTUnwrap(user["observations"] as? [String: Any])
        return try XCTUnwrap(obs["catalog"] as? [[String: Any]])
    }
    private func run(_ args: [String]) throws -> (Int32, Data, Data) {
        let process = Process()
        // SwiftPM builds executable products before running their dependent tests.
        let package = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent()
        process.executableURL = package.appendingPathComponent(".build/debug/coglet-plan")
        process.arguments = args
        // Files avoid pipe-capacity deadlocks for the large-output fixtures.
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        let stdout = dir.appendingPathComponent("stdout")
        let stderr = dir.appendingPathComponent("stderr")
        XCTAssertTrue(FileManager.default.createFile(atPath: stdout.path, contents: nil))
        XCTAssertTrue(FileManager.default.createFile(atPath: stderr.path, contents: nil))
        let out = try FileHandle(forWritingTo: stdout)
        let err = try FileHandle(forWritingTo: stderr)
        defer { try? out.close(); try? err.close() }
        process.standardOutput = out
        process.standardError = err
        try process.run()
        process.waitUntilExit()
        return (process.terminationStatus, try Data(contentsOf: stdout), try Data(contentsOf: stderr))
    }

    func testCommandBuildsExactGatewayInput() throws {
        try fixture { _, args in
            let expected = PlanningPrompt(identity: "planner e\u{301}",
                instructions: "Standing\r\n\tquotes: \" / \\ café", kit: ["used", "idle"],
                replySchema: .object([("z", .integer(1)), ("a", .string("e\u{301}"))]),
                observations: .object([("tick", .integer(2))]), events: .array([]), goals: .array([]), program: .null)
                .gatewayInput()
            let output = try run(args)
            XCTAssertEqual(output.0, 0)
            XCTAssertTrue(output.2.isEmpty)
            let actual = try XCTUnwrap(JSONSerialization.jsonObject(with: output.1) as? [String: String])
            XCTAssertEqual(Set(actual.keys), Set(["system", "user"]))
            for key in ["system", "user"] {
                XCTAssertEqual(Array(actual[key]!.utf8), Array(expected[key]!.utf8))
            }
        }
    }

    func testCommandDefersOnlyCompleteUnusedHistory() throws {
        try fixture { dir, args in
            let complete = try entries(catalogArgs(dir, args, config()))
            XCTAssertEqual(complete.map { $0["presentation"] as? String }, ["full_schema", "names_only"])
            let incomplete = try entries(catalogArgs(dir, args, config(complete: false)))
            XCTAssertEqual(incomplete.map { $0["presentation"] as? String }, ["full_schema", "full_schema"])
            var absent = config()
            absent["history"] = NSNull()
            XCTAssertEqual(try entries(catalogArgs(dir, args, absent)).map { $0["presentation"] as? String },
                           ["full_schema", "full_schema"])
            var partial = config()
            var history = partial["history"] as! [String: Any]
            history["coverage"] = ["start": 0, "end": 9]
            partial["history"] = history
            XCTAssertEqual(try entries(catalogArgs(dir, args, partial)).map { $0["presentation"] as? String },
                           ["full_schema", "full_schema"])
        }
    }

    func testCommandRestoresExactPinnedSchemas() throws {
        try fixture { dir, args in
            let a = try catalogArgs(dir, args, config(requested: ["idle"]))
            let output = try run(a)
            XCTAssertEqual(output.0, 0)
            let full = try entries(a)
            XCTAssertEqual(full[1]["presentation"] as? String, "full_schema")
            XCTAssertEqual(Array((full[1]["schema"] as! String).utf8), Array(schema.utf8))
            XCTAssertEqual(try entries(catalogArgs(dir, args, config()))[1]["presentation"] as? String, "names_only")
        }
    }

    func testCommandPreservesStandingPrefixBytes() throws {
        try fixture { dir, args in
            let original = try envelope(args)["system"]!
            let deferred = try envelope(catalogArgs(dir, args, config()))["system"]!
            let expanded = try envelope(catalogArgs(dir, args, config(requested: ["idle"])))["system"]!
            try encoded(["observations": "new private tail", "events": [1], "goals": true, "program": 42])
                .write(to: dir.appendingPathComponent("tail.json"))
            let changed = try envelope(args)["system"]!
            for value in [deferred, expanded, changed] {
                XCTAssertEqual(Array(original.utf8), Array(value.utf8))
            }
        }
    }

    func testCommandRefusesInvalidOrOversizedInputWithoutOutput() throws {
        try fixture { dir, args in
            let validTail = try Data(contentsOf: dir.appendingPathComponent("tail.json"))
            let badTails: [Data] = [
                Data("{\"observations\":null,\"events\":[],\"goals\":[],\"program\":null,\"private-extra\":1}".utf8),
                Data("{\"observations\":1,\"\\u006fbservations\":2,\"events\":[],\"goals\":[],\"program\":null}".utf8),
                Data("{\"observations\":{\"x\":1,\"x\":2},\"events\":[],\"goals\":[],\"program\":null}".utf8),
                Data("{\"observations\":1.5,\"events\":[],\"goals\":[],\"program\":null}".utf8),
                Data("{\"observations\":9007199254740992,\"events\":[],\"goals\":[],\"program\":null}".utf8),
                Data("{\"observations\":1e2,\"events\":[],\"goals\":[],\"program\":null}".utf8),
                Data("{\"observations\":01,\"events\":[],\"goals\":[],\"program\":null}".utf8),
                Data("{\"observations\":\"\\uD800\",\"events\":[],\"goals\":[],\"program\":null}".utf8),
                Data((String(repeating: "[", count: 34) + "0" + String(repeating: "]", count: 34)).utf8),
                Data([0xff]), Data(repeating: 32, count: Command.maximumFileBytes + 1),
                Data("null private marker".utf8)
            ]
            func refuses(_ a: [String]) throws {
                let output = try run(a)
                XCTAssertEqual(output.0, 1)
                XCTAssertTrue(output.1.isEmpty)
                XCTAssertEqual(String(decoding: output.2, as: UTF8.self), "coglet-plan: invalid or over-limit input\n")
            }
            for data in badTails {
                try data.write(to: dir.appendingPathComponent("tail.json"))
                try refuses(args)
            }
            try validTail.write(to: dir.appendingPathComponent("tail.json"))
            for ids in [["missing-private-id"], ["idle", "idle"]] {
                try refuses(catalogArgs(dir, args, config(requested: ids)))
            }
            var invalidTime = config()
            invalidTime["logical_time"] = 9
            try refuses(catalogArgs(dir, args, invalidTime))
            var invalidHistory = config()
            var history = invalidHistory["history"] as! [String: Any]
            history["revision"] = 8
            invalidHistory["history"] = history
            try refuses(catalogArgs(dir, args, invalidHistory))
            var replacement = config()
            replacement["schema"] = "model replacement"
            try refuses(catalogArgs(dir, args, replacement))
            try refuses(["--template", args[1], "--template", args[1]])
            try refuses(["--unknown", "private path", "--tail", args[3]])
            try refuses(["--template", dir.path, "--tail", args[3]])
            try refuses(["--template", dir.appendingPathComponent("missing-private-name").path, "--tail", args[3]])
            // Every file is under its cap; escaped outer output exceeds the envelope cap.
            var hugeTemplate = template
            hugeTemplate["instructions"] = String(repeating: "\u{1}", count: 160_000)
            var hugeTail = tail
            hugeTail["observations"] = String(repeating: "\u{1}", count: 160_000)
            try encoded(hugeTemplate).write(to: dir.appendingPathComponent("template.json"))
            try encoded(hugeTail).write(to: dir.appendingPathComponent("tail.json"))
            try refuses(args)
        }
    }

    func testCommandLeavesInputsUnchanged() throws {
        try fixture { dir, args in
            let a = try catalogArgs(dir, args, config(requested: ["idle"]))
            let urls = ["template.json", "tail.json", "catalog.json"].map { dir.appendingPathComponent($0) }
            let before = try urls.map { try Data(contentsOf: $0) }
            XCTAssertEqual(try run(a).0, 0)
            let first = try Command.compile(a)
            XCTAssertEqual(first, try Command.compile(a))
            XCTAssertThrowsError(try Command.compile(a + ["--private", "value"]))
            XCTAssertEqual(try urls.map { try Data(contentsOf: $0) }, before)
        }
    }
}
