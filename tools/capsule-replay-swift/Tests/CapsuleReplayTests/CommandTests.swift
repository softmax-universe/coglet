import Foundation
import XCTest
import CogletSurface

final class CommandTests: XCTestCase {
    private var package: URL {
        URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent()
    }
    private var fixtures: URL { package.appendingPathComponent("Fixtures") }
    private func fixture(_ name: String) throws -> Data {
        try Data(contentsOf: fixtures.appendingPathComponent(name))
    }
    private func temporary() throws -> URL {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        addTeardownBlock { try FileManager.default.removeItem(at: dir) }
        return dir
    }
    private func executable() throws -> URL {
        // SwiftPM places the product next to the xctest binary (inside a bundle
        // on macOS). No nested swift build, network, or test-only command path.
        var url = URL(fileURLWithPath: CommandLine.arguments[0]).deletingLastPathComponent()
        for _ in 0..<5 {
            let candidate = url.appendingPathComponent("capsule-replay")
            if FileManager.default.isExecutableFile(atPath: candidate.path) { return candidate }
            url.deleteLastPathComponent()
        }
        throw NSError(domain: "missing capsule-replay product", code: 1)
    }
    private struct Output {
        let code: Int32
        let stdout: Data
        let stderr: Data
        func object() throws -> [String: Any] {
            try XCTUnwrap(JSONSerialization.jsonObject(with: stdout) as? [String: Any])
        }
    }
    private func command(_ args: [String]) throws -> Output {
        let dir = try temporary()
        let out = dir.appendingPathComponent("stdout"), err = dir.appendingPathComponent("stderr")
        XCTAssertTrue(FileManager.default.createFile(atPath: out.path, contents: nil))
        XCTAssertTrue(FileManager.default.createFile(atPath: err.path, contents: nil))
        let stdout = try FileHandle(forWritingTo: out), stderr = try FileHandle(forWritingTo: err)
        defer { try? stdout.close(); try? stderr.close() }
        let process = Process()
        process.executableURL = try executable()
        process.arguments = args
        process.standardOutput = stdout; process.standardError = stderr
        try process.run()
        let deadline = Date().addingTimeInterval(20)
        while process.isRunning && Date() < deadline { Thread.sleep(forTimeInterval: 0.01) }
        if process.isRunning { process.terminate(); XCTFail("command exceeded bounded replay deadline") }
        process.waitUntilExit()
        return Output(code: process.terminationStatus, stdout: try Data(contentsOf: out), stderr: try Data(contentsOf: err))
    }
    private func replay(archive: Data? = nil, params: Data? = nil, state: Data? = nil) throws -> Output {
        let dir = try temporary()
        let files = ["archive": try archive ?? fixture("archive.json"),
                     "parameters": try params ?? fixture("parameters.json"),
                     "initial-state": try state ?? fixture("initial-state.json")]
        var args: [String] = []
        for key in ["archive", "parameters", "initial-state"] {
            let url = dir.appendingPathComponent(key)
            try files[key]!.write(to: url)
            args += ["--" + key, url.path]
        }
        return try command(args)
    }
    private func contains(_ data: Data, _ text: String, file: StaticString = #filePath, line: UInt = #line) {
        XCTAssertNotNil(data.range(of: Data(text.utf8)), file: file, line: line)
    }
    private func digest(_ data: Data) throws -> String {
        var lint = PromptPrefixLint(enabled: true)
        _ = lint.commitAcceptedRequest(system: try XCTUnwrap(String(data: data, encoding: .utf8)))
        return "sha256:" + (try XCTUnwrap(lint.baselineSHA256))
    }

    func testCommandParameterizedReplayUsesExistingCompiler() throws {
        let out = try command(["--trial", fixtures.appendingPathComponent("trial.json").path])
        XCTAssertEqual(out.code, 0); XCTAssertTrue(out.stderr.isEmpty)
        let object = try out.object()
        let capsule = try SkillCapsule.compile(recorded: fixture("archive.json"))
        let result = try capsule.replay(params: fixture("parameters.json"), initialState: fixture("initial-state.json"))
        XCTAssertEqual(object["status"] as? String, "completed")
        XCTAssertEqual(object["traceDigest"] as? String, capsule.traceDigest)
        XCTAssertEqual(capsule.traceDigest, "sha256:c38314738ccd3fb4fce7118635a26a4a786b68621e77afbe9d2433eaf312800a")
        XCTAssertEqual(object["stateHash"] as? String, result.stateHash)
        XCTAssertEqual(result.stateHash, "sha256:7c60eedb7e413e21207aad8b592c982ce7341366bb778340b6d38bd18e954bec")
        contains(out.stdout, "\"state\":" + String(decoding: result.state, as: UTF8.self))
        let actions = try XCTUnwrap(object["actions"] as? [[String: Any]])
        XCTAssertEqual(actions.compactMap { $0["op"] as? String }, result.actions.map(\.op))
        for action in result.actions { contains(out.stdout, "\"args\":" + String(decoding: action.args, as: UTF8.self)) }
        XCTAssertTrue(object["residual"] is NSNull)
    }

    func testCommandLateGuardTripPreservesCommittedState() throws {
        let out = try command(["--trial", fixtures.appendingPathComponent("late-trial.json").path])
        XCTAssertEqual(out.code, 0); XCTAssertTrue(out.stderr.isEmpty)
        let object = try out.object()
        XCTAssertEqual(object["status"] as? String, "residual")
        XCTAssertEqual((object["actions"] as? [Any])?.count, 1)
        let residual = try XCTUnwrap(object["residual"] as? [String: Any])
        XCTAssertEqual(residual["region"] as? Int, 1)
        XCTAssertEqual(residual["reason"] as? String, "postcondition")
        XCTAssertEqual(residual["op"] as? String, "llm.complete")
        XCTAssertEqual(residual["sourceSkill"] as? String, "sha256:" + String(repeating: "a", count: 64))
        XCTAssertEqual(residual["instructions"] as? String, "Reconsider the source skill using the current inventory observation.")
        let state = #"{"available":"birch","ready":true,"selected":"birch","staged":null}"#
        contains(out.stdout, "\"state\":" + state)
        contains(out.stdout, #""params":{"item":"birch"},"state":"# + state)
        let capsule = try SkillCapsule.compile(recorded: fixture("late-archive.json"))
        let result = try capsule.replay(params: fixture("parameters.json"), initialState: fixture("initial-state.json"))
        XCTAssertEqual(object["stateHash"] as? String, result.stateHash)
        XCTAssertEqual(String(decoding: result.state, as: UTF8.self), state)
    }

    func testCommandCanonicalStateAndArgumentsRemainByteExact() throws {
        // Carry canonical-equivalent but byte-distinct keys, numeric thresholds,
        // negative zero and literal/escaped separators through both state/args.
        var archive = String(decoding: try fixture("archive.json"), as: UTF8.self)
        archive = archive.replacingOccurrences(of: #""args":{"record":{"item":{"param":"item"}}}"#,
                                               with: #""args":{"state":["payload"]}"#)
        archive = archive.replacingOccurrences(of: #""args":{"record":{"item":{"state":["selected"]}}}"#,
                                               with: #""args":{"state":["payload"]}"#)
        let payload = #"{"é":"é","e\u0301":"e\u0301","😀":[null,true,false,-0,0.000001,1e-7,1e20,1e21],"escape":"\\u2028","separator":"\u2028"}"#
        archive = archive.replacingOccurrences(of: #""args":{"item":"oak"}"#, with: "\"args\":" + payload)
        // Ground the payload in every archived snapshot.
        archive = archive.replacingOccurrences(of: #""ready":true}"#, with: "\"ready\":true,\"payload\":" + payload + "}")
        let state = Data((#"{"available":"birch","selected":null,"staged":null,"ready":true,"payload":"# + payload + "}").utf8)
        let recording = Data(archive.utf8)
        let out = try replay(archive: recording, state: state)
        XCTAssertEqual(out.code, 0); XCTAssertTrue(out.stderr.isEmpty)
        let result = try SkillCapsule.compile(recorded: recording).replay(params: fixture("parameters.json"), initialState: state)
        XCTAssertEqual(result.actions.count, 2)
        for action in result.actions { contains(out.stdout, "\"args\":" + String(decoding: action.args, as: UTF8.self)) }
        contains(out.stdout, "\"state\":" + String(decoding: result.state, as: UTF8.self))
        let canonical = #"{"escape":"\\u2028","é":"é","separator":" ","é":"é","😀":[null,true,false,0,0.000001,1e-7,100000000000000000000,1e+21]}"#
        XCTAssertEqual(result.actions[0].args, Data(canonical.utf8))
    }

    func testCommandMalformedOrOversizedInputProducesNoOutput() throws {
        let secret = "PRIVATE_PAYLOAD_DO_NOT_ECHO"
        let malformed = [Data(("{} " + secret).utf8), Data(repeating: 32, count: 65_537),
                         Data([0xff]), Data((String(repeating: "[", count: 129) + "0" + String(repeating: "]", count: 129)).utf8)]
        for bad in malformed {
            for field in 0..<3 {
                let out = try replay(archive: field == 0 ? bad : nil, params: field == 1 ? bad : nil, state: field == 2 ? bad : nil)
                XCTAssertNotEqual(out.code, 0); XCTAssertTrue(out.stdout.isEmpty)
                XCTAssertEqual(out.stderr, Data("capsule-replay: invalid input or output failure\n".utf8))
            }
        }
        let duplicate = Data(#"{"item":"birch","\u0069tem":"birch"}"#.utf8)
        XCTAssertTrue(try replay(params: duplicate).stdout.isEmpty)
        for args in [[], ["--archive", secret], ["--trial", secret],
                     ["--archive", secret, "--archive", secret, "--parameters", secret]] {
            let out = try command(args)
            XCTAssertNotEqual(out.code, 0); XCTAssertTrue(out.stdout.isEmpty)
            XCTAssertFalse(String(decoding: out.stderr, as: UTF8.self).contains(secret))
        }
        let dir = try temporary(), trial = dir.appendingPathComponent("trial.json")
        for bad in [Data("{} private-tail".utf8), Data(repeating: 32, count: 4097), Data("[]".utf8)] {
            try bad.write(to: trial)
            let out = try command(["--trial", trial.path])
            XCTAssertNotEqual(out.code, 0); XCTAssertTrue(out.stdout.isEmpty)
        }
    }

    func testCommandRepeatedReplayAndInputHashesAreIdentical() throws {
        let names = ["archive.json", "parameters.json", "initial-state.json"]
        let before = try names.map(fixture)
        let first = try replay()
        XCTAssertEqual(first.code, 0)
        for _ in 0..<4 { XCTAssertEqual(try replay().stdout, first.stdout) }
        let object = try first.object()
        let hashes = try XCTUnwrap(object["inputHashes"] as? [String: String])
        for (index, key) in ["archive", "parameters", "initialState"].enumerated() {
            XCTAssertEqual(hashes[key], try digest(before[index]))
        }
        XCTAssertEqual(try names.map(fixture), before)
        // Raw-input digest changes with whitespace while semantic digest does not.
        let padded = try replay(params: before[1] + Data(" ".utf8))
        XCTAssertEqual(padded.code, 0)
        let changed = try padded.object()
        XCTAssertEqual(changed["stateHash"] as? String, object["stateHash"] as? String)
        XCTAssertEqual(changed["traceDigest"] as? String, object["traceDigest"] as? String)
        XCTAssertNotEqual((changed["inputHashes"] as? [String: String])?["parameters"], hashes["parameters"])
    }
}
