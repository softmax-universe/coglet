import XCTest
import Darwin
import CryptoKit

/// Actual app registry/Swift SDK + coglet-mock Rust peer. The same Python oracle
/// runs against the behavioral mock; XCUI supplies independent rendered witnesses.
final class SettingsSafetyWireTests: XCTestCase {
    private struct Failure: Swift.Error {}
    @MainActor
    private func wait(_ predicate: @escaping @MainActor () -> Bool, timeout: TimeInterval = 10) throws {
        let expectation = XCTNSPredicateExpectation(predicate: NSPredicate { _, _ in
            MainActor.assumeIsolated { predicate() }
        }, object: nil)
        guard XCTWaiter.wait(for: [expectation], timeout: timeout) == .completed else {
            XCTFail("Settings/safety wire witness timed out"); throw Failure()
        }
    }

    @MainActor
    private func run(_ name: String, witness: String? = nil) throws {
        let environment = ProcessInfo.processInfo.environment
        let peer = try XCTUnwrap(environment["SOFTMAX_APP_MOCK_PEER"])
        let common = try XCTUnwrap(environment["SOFTMAX_APP_COMMON_RUNNER"])
        let runner = URL(fileURLWithPath: common).deletingLastPathComponent().appendingPathComponent("settings_safety_wire.py")
        XCTAssertTrue(FileManager.default.isExecutableFile(atPath: peer))
        XCTAssertTrue(FileManager.default.fileExists(atPath: runner.path))
        let temporary = FileManager.default.temporaryDirectory.resolvingSymlinksInPath()
        let directory = temporary.appendingPathComponent("ss-" + String(UUID().uuidString.prefix(8)))
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: false,
                                               attributes: [.posixPermissions: 0o700])
        defer { try? FileManager.default.removeItem(at: directory) }
        let evidence = directory.appendingPathComponent("evidence")
        let app = XCUIApplication()
        app.launchArguments = ["--ui-testing", "--sdk-wire-proof-directory", directory.path,
            "--sdk-wire-proof-profile", "settings_safety"]
        let sensitive = name == "with_capability" || name == "secrets"
        if sensitive { app.launchArguments.append("--sdk-wire-proof-sensitive-resource") }
        var credentialCanaries: [String] = []
        if name == "credentials" {
            func token() -> String { UUID().uuidString.replacingOccurrences(of: "-", with: "").lowercased() }
            let key = token() + token(), invite = token() + token()
            credentialCanaries = [key, invite]
            let url = directory.appendingPathComponent("credentials.json")
            try JSONSerialization.data(withJSONObject: ["identity": key, "invite": invite]).write(to: url)
            try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: url.path)
            app.launchArguments.append("--sdk-wire-proof-credentials")
        }
        app.launchEnvironment["TMPDIR"] = temporary.path
        let process = Process()
        let stdout = directory.appendingPathComponent("runner-stdout"), stderr = directory.appendingPathComponent("runner-stderr")
        FileManager.default.createFile(atPath: stdout.path, contents: nil)
        FileManager.default.createFile(atPath: stderr.path, contents: nil)
        let output = try FileHandle(forWritingTo: stdout), errors = try FileHandle(forWritingTo: stderr)
        defer { try? output.close(); try? errors.close() }
        func safe(_ data: Data) -> Data {
            let leaked = credentialCanaries.contains { data.range(of: Data($0.utf8)) != nil }
            XCTAssertFalse(leaked, "credential canary escaped private fixture")
            return leaked ? Data("Evidence withheld: credential canary detected".utf8) : data
        }
        defer {
            if process.isRunning {
                process.terminate()
                let deadline = Date().addingTimeInterval(4)
                while process.isRunning && Date() < deadline { RunLoop.current.run(until: Date().addingTimeInterval(0.02)) }
                if process.isRunning { _ = Darwin.kill(process.processIdentifier, SIGKILL) }
            }
            for file in ["result.json", "wire.jsonl", "peer-stderr.txt"] {
                if let bytes = try? Data(contentsOf: evidence.appendingPathComponent(file)) {
                    let attachment = XCTAttachment(data: safe(bytes), uniformTypeIdentifier: "public.data")
                    attachment.name = "settings-safety-" + name + "-" + file
                    attachment.lifetime = .keepAlways; add(attachment)
                }
            }
            for file in ["failure.json", "status", "credential-witness", "runner-stdout", "runner-stderr"] {
                let url = directory.appendingPathComponent(file)
                // Do not let a known-absent optional diagnostic read overwrite
                // the original thrown runner/witness error in XCTest reporting.
                if FileManager.default.fileExists(atPath: url.path), let bytes = try? Data(contentsOf: url) {
                    let attachment = XCTAttachment(data: safe(bytes), uniformTypeIdentifier: "public.data")
                    attachment.name = "settings-safety-" + name + "-" + file
                    attachment.lifetime = .keepAlways; add(attachment)
                }
            }
            // Never attach credentials.json or l/ledger.cbor: original authorized
            // secret input remains private action/audit data, not an observation.
            app.terminate()
        }
        app.launch()
        let path = directory.appendingPathComponent("socket-path")
        try wait { FileManager.default.fileExists(atPath: path.path) }
        let socket = try String(contentsOf: path, encoding: .utf8)
        process.executableURL = URL(fileURLWithPath: "/usr/bin/python3")
        process.arguments = [runner.path, "--peer", peer, "--socket", socket,
                             "--evidence", evidence.path, "--case", name]
        if witness != nil { process.arguments?.append("--ui-witness") }
        process.standardOutput = output; process.standardError = errors
        try process.run()
        if let witness {
            let names = witness == "secure_redacted" ? (0..<4).map { "secure_input_\($0)" } : [witness]
            for name in names {
                let request = evidence.appendingPathComponent("ui-witness-" + name + ".json")
                try wait({ FileManager.default.fileExists(atPath: request.path) || !process.isRunning }, timeout: 45)
                guard FileManager.default.fileExists(atPath: request.path) else {
                    XCTFail("Settings safety runner exited before native witness \(name), status \(process.terminationStatus)")
                    return
                }
                let data = try Data(contentsOf: request)
                let expected = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
                XCTAssertEqual(expected["name"] as? String, name)
                if name == "sound_cues" {
                    let checkbox = app.windows["Softmax Settings"].descendants(matching: .any)["settings.audio.sound_cues"]
                    XCTAssertTrue(checkbox.waitForExistence(timeout: 5))
                    try wait { (checkbox.value as? NSNumber)?.intValue == 0 || checkbox.value as? String == "0" }
                    XCTAssertEqual(expected["value"] as? Bool, false)
                } else {
                    let field = app.secureTextFields["settings.hub.pairing.code"]
                    XCTAssertTrue(field.waitForExistence(timeout: 5))
                    try wait { field.value(forKey: "hasKeyboardFocus") as? Bool == true }
                    let native = directory.appendingPathComponent("secure-input-witness.json")
                    try wait {
                        guard let bytes = try? Data(contentsOf: native),
                              let value = (try? JSONSerialization.jsonObject(with: bytes)) as? [String: Any] else { return false }
                        return value["name"] as? String == name
                    }
                    let result = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(contentsOf: native)) as? [String: Any])
                    XCTAssertEqual(Set(result.keys), ["name", "matches"])
                    XCTAssertEqual(result["matches"] as? Bool, true, "actual secure binding did not receive private input")
                    guard result["matches"] as? Bool == true else { throw Failure() }
                    let attachment = XCTAttachment(data: try Data(contentsOf: native), uniformTypeIdentifier: "public.json")
                    attachment.name = "native-binding-" + name; attachment.lifetime = .keepAlways; add(attachment)
                }
                try Data(name.utf8).write(to: evidence.appendingPathComponent("ui-witness-ack-" + name), options: .atomic)
            }
        }
        try wait({ !process.isRunning }, timeout: 90)
        guard process.terminationStatus == 0 else {
            XCTFail("Settings safety runner exited with status \(process.terminationStatus)")
            return
        }
        let report = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(contentsOf: evidence.appendingPathComponent("result.json"))) as? [String: Any])
        XCTAssertEqual(report["name"] as? String, "softmax_app_settings_safety_common_wire")
        XCTAssertEqual(report["case"] as? String, name)
        XCTAssertEqual(report["status"] as? String, "passed")
        let steps = try XCTUnwrap(report["steps"] as? [[String: Any]])
        XCTAssertGreaterThan(steps.count, 1)
        XCTAssertTrue(steps.allSatisfy { $0["status"] as? String == "passed" })
        let source = try Data(contentsOf: runner)
        let digest = SHA256.hash(data: source).map { String(format: "%02x", $0) }.joined()
        XCTAssertEqual(report["runner_sha256"] as? String, digest)
        try wait { (try? String(contentsOf: directory.appendingPathComponent("status"), encoding: .utf8)) == "closed" }
        if name == "credentials" {
            let fixture = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(contentsOf: directory.appendingPathComponent("credential-witness"))) as? [String: Any])
            XCTAssertEqual(fixture["seeded"] as? Bool, true)
            XCTAssertEqual(fixture["key_started"] as? Bool, true)
            XCTAssertEqual(fixture["token_connected"] as? Bool, true)
            XCTAssertEqual(fixture["installs"] as? Int, 1)
            XCTAssertEqual(fixture["stopped"] as? Bool, true)
        }
    }

    @MainActor func test_softmax_app_settings_read_write() throws {
        try run("settings", witness: "sound_cues")
    }
    @MainActor func test_softmax_app_sensitive_controls_refused_without_capability() throws {
        try run("without_capability")
    }
    @MainActor func testUnqualifiedOSAndRuntimeCommandsStayRefusedWithSensitiveCapability() throws {
        try run("with_capability")
    }
    @MainActor func test_softmax_app_secrets_never_observable() throws {
        try run("secrets", witness: "secure_redacted")
    }
    @MainActor func testIdentityAndInvitationNeverObservableThroughRealHubAccount() throws {
        try run("credentials")
    }
}
