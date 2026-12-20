import XCTest
import Darwin
import CryptoKit
import CogletTypes

/// Native endpoint for the identical language-neutral scenario also applied to
/// the behavioral mock. Existing AppSurfaceWireTests retain extra AX witnesses.
final class AppSurfaceCommonConformanceTests: XCTestCase {
    @MainActor
    private func wait(_ predicate: @escaping @MainActor () -> Bool, timeout: TimeInterval = 8) throws {
        let expectation = XCTNSPredicateExpectation(predicate: NSPredicate { _, _ in
            MainActor.assumeIsolated { predicate() }
        }, object: nil)
        guard XCTWaiter.wait(for: [expectation], timeout: timeout) == .completed else {
            XCTFail("common app wire scenario timed out")
            throw NSError(domain: "CommonAppWire", code: 1)
        }
    }

    @MainActor
    func test_softmax_app_catalog_common_wire_conformance() throws {
        try runCommonConformance(controls: false)
    }
    @MainActor
    func test_softmax_app_controls_common_wire_conformance() throws {
        try runCommonConformance(controls: true)
    }
    @MainActor
    private func runCommonConformance(controls: Bool) throws {
        let environment = ProcessInfo.processInfo.environment
        let peer = try XCTUnwrap(environment["SOFTMAX_APP_MOCK_PEER"])
        let runner = try XCTUnwrap(environment["SOFTMAX_APP_COMMON_RUNNER"])
        XCTAssertTrue(FileManager.default.isExecutableFile(atPath: peer))
        XCTAssertTrue(FileManager.default.isExecutableFile(atPath: "/usr/bin/python3"))
        XCTAssertTrue(FileManager.default.fileExists(atPath: runner))
        let temp = FileManager.default.temporaryDirectory.resolvingSymlinksInPath()
        let directory = temp.appendingPathComponent("sc-" + String(UUID().uuidString.prefix(8)))
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: false,
                                               attributes: [.posixPermissions: 0o700])
        defer { try? FileManager.default.removeItem(at: directory) }
        let app = XCUIApplication()
        app.launchArguments = ["--ui-testing", "--sdk-wire-proof-directory", directory.path]
        if controls { app.launchArguments += ["--sdk-wire-proof-profile", "controls"] }
        app.launchEnvironment["TMPDIR"] = temp.path
        app.launch()
        defer { app.terminate() }
        let evidence = directory.appendingPathComponent("common-evidence")
        let process = Process()
        // No credential fixture, audio capture, network, runtime guest, or
        // permission/identity mutation is selected by this isolated launch.
        defer {
            if process.isRunning {
                process.terminate() // Python handles SIGTERM with owned-peer cleanup.
                let deadline = Date().addingTimeInterval(4)
                while process.isRunning && Date() < deadline {
                    RunLoop.current.run(until: Date().addingTimeInterval(0.02))
                }
                if process.isRunning {
                    _ = Darwin.kill(process.processIdentifier, SIGKILL)
                    let killDeadline = Date().addingTimeInterval(2)
                    while process.isRunning && Date() < killDeadline {
                        RunLoop.current.run(until: Date().addingTimeInterval(0.02))
                    }
                }
                XCTAssertFalse(process.isRunning, "common runner was not reaped before evidence cleanup")
            }
            for name in ["result.json", "wire.jsonl", "commands.json", "peer-stderr.txt"] {
                if let data = try? Data(contentsOf: evidence.appendingPathComponent(name)) {
                    let attachment = XCTAttachment(data: data, uniformTypeIdentifier: "public.data")
                    attachment.name = "native-common-wire-" + name
                    attachment.lifetime = .keepAlways; add(attachment)
                }
            }
            for name in ["runner-stdout", "runner-stderr", "failure.json", "status"] {
                let url = directory.appendingPathComponent(name)
                if FileManager.default.fileExists(atPath: url.path), let data = try? Data(contentsOf: url) {
                    let attachment = XCTAttachment(data: data, uniformTypeIdentifier: "public.data")
                    attachment.name = "native-common-wire-" + name
                    attachment.lifetime = .keepAlways; add(attachment)
                }
            }
            let tree = XCTAttachment(string: app.debugDescription)
            tree.name = "native-common-wire-final-AX"; tree.lifetime = .keepAlways; add(tree)
        }
        let path = directory.appendingPathComponent("socket-path")
        try wait { FileManager.default.fileExists(atPath: path.path) }
        let socket = try String(contentsOf: path, encoding: .utf8)
        let stdout = directory.appendingPathComponent("runner-stdout")
        let stderr = directory.appendingPathComponent("runner-stderr")
        FileManager.default.createFile(atPath: stdout.path, contents: nil)
        FileManager.default.createFile(atPath: stderr.path, contents: nil)
        let output = try FileHandle(forWritingTo: stdout)
        let errors = try FileHandle(forWritingTo: stderr)
        defer { try? output.close(); try? errors.close() }
        process.executableURL = URL(fileURLWithPath: "/usr/bin/python3")
        process.arguments = [runner, "--peer", peer, "--socket", socket, "--evidence", evidence.path]
        let scenarioName = controls ? "controls.scenario" : "views-focus.scenario"
        let scenarioURL = URL(fileURLWithPath: runner).deletingLastPathComponent().appendingPathComponent(scenarioName)
        if controls { process.arguments! += ["--profile", "controls", "--scenario", scenarioURL.path] }
        process.standardOutput = output; process.standardError = errors
        try process.run()
        try wait({ !process.isRunning }, timeout: 90)
        guard process.terminationStatus == 0 else {
            XCTFail("Common wire runner exited with status \(process.terminationStatus)")
            return
        }
        let result = try Data(contentsOf: evidence.appendingPathComponent("result.json"))
        let report = try XCTUnwrap(JSONSerialization.jsonObject(with: result) as? [String: Any])
        XCTAssertEqual(report["status"] as? String, "passed")
        XCTAssertEqual(report["name"] as? String, controls ? "softmax_app_controls_common_wire" : "softmax_app_views_focus_common_wire")
        let steps = try XCTUnwrap(report["steps"] as? [[String: Any]])
        XCTAssertFalse(steps.isEmpty)
        XCTAssertTrue(steps.allSatisfy { $0["status"] as? String == "passed" })
        let runnerURL = URL(fileURLWithPath: runner)
        let scenarioData = try Data(contentsOf: scenarioURL)
        let scenario = try XCTUnwrap(JSONSerialization.jsonObject(with: scenarioData) as? [String: Any])
        let expectedSteps = try XCTUnwrap(scenario["steps"] as? [[String: Any]])
        XCTAssertEqual(steps.count, expectedSteps.count)
        for (index, pair) in zip(steps, expectedSteps).enumerated() {
            XCTAssertEqual(pair.0["step"] as? Int, index)
            XCTAssertEqual(pair.0["kind"] as? String, pair.1["kind"] as? String)
        }
        func digest(_ data: Data) -> String {
            SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined()
        }
        XCTAssertEqual(report["scenario_sha256"] as? String, digest(scenarioData))
        XCTAssertEqual(report["runner_sha256"] as? String, digest(try Data(contentsOf: runnerURL)))
        try wait { (try? String(contentsOf: directory.appendingPathComponent("status"), encoding: .utf8)) == "closed" }
        let ledger = try Data(contentsOf: directory.appendingPathComponent("l/ledger.cbor"))
        guard case .map(let entries) = try CogletTypes.CBORCodec.decodeProfile(Array(ledger)) else {
            XCTFail("closed native SDK ledger is not a map"); return
        }
        XCTAssertEqual(entries.first { $0.key == "running" }?.value, .boolean(false))
        XCTAssertEqual(entries.first { $0.key == "killed" }?.value, .boolean(false))
        XCTAssertFalse(app.windows["Softmax Settings"].exists)
    }
}
