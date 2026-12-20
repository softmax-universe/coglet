import XCTest
@testable import SoftmaxCore
#if canImport(Darwin)
import Darwin
#else
import Glibc
#endif

final class ExternalAdapterTests: XCTestCase {
    private func data(_ changes: [String: Any] = [:]) throws -> Data {
        var fields: [String: Any] = ["id": "test-adapter", "name": "Test adapter",
            "executable": "current/adapter", "signing_identifier": "com.example.adapter"]
        fields.merge(changes) { _, new in new }
        return try JSONSerialization.data(withJSONObject: fields)
    }

    func testManifestValidation() throws {
        let manifest = try JSONDecoder().decode(ExternalAdapterManifest.self, from: data())
        XCTAssertFalse(manifest.enabledByDefault)
        XCTAssertEqual(manifest.arguments, [])
        XCTAssertEqual(manifest.environment, [:])
        for path in ["/bin/sh", "../escape", "current/../escape", "current//adapter", "./adapter", ""] {
            XCTAssertThrowsError(try JSONDecoder().decode(ExternalAdapterManifest.self, from: data(["executable": path])))
        }
        for id in ["..", ".", "a/b", "", "a\n"] {
            XCTAssertThrowsError(try JSONDecoder().decode(ExternalAdapterManifest.self, from: data(["id": id])))
        }
        XCTAssertThrowsError(try JSONDecoder().decode(ExternalAdapterManifest.self, from: data(["signing_identifier": "bad\" requirement"])))
        XCTAssertEqual(ExternalAdapterVerification.teamIdentifier, "Z7589R323Y")
    }

    func testPrivateInstallation() throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: root) }
        let dir = root.appendingPathComponent("test-adapter")
        let current = dir.appendingPathComponent("current")
        try FileManager.default.createDirectory(at: current, withIntermediateDirectories: true,
            attributes: [.posixPermissions: 0o700])
        for url in [root, dir, current] { try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: url.path) }
        let file = dir.appendingPathComponent("manifest.json")
        try data().write(to: file)
        try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: file.path)
        let executable = current.appendingPathComponent("adapter")
        try Data("#!/bin/sh\nexit 0\n".utf8).write(to: executable)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: executable.path)
        XCTAssertNoThrow(try ExternalAdapterVerification.load(root: root, id: "test-adapter"))
        for (url, mode) in [(root, 0o700), (dir, 0o700), (current, 0o700), (file, 0o600), (executable, 0o700)] {
            try FileManager.default.setAttributes([.posixPermissions: mode | 0o040], ofItemAtPath: url.path)
            XCTAssertThrowsError(try ExternalAdapterVerification.load(root: root, id: "test-adapter"))
            try FileManager.default.setAttributes([.posixPermissions: mode], ofItemAtPath: url.path)
        }
        for url in [executable, file, current, dir, root] {
            let saved = url.appendingPathExtension("saved")
            try FileManager.default.moveItem(at: url, to: saved)
            try FileManager.default.createSymbolicLink(at: url, withDestinationURL: saved)
            XCTAssertThrowsError(try ExternalAdapterVerification.load(root: root, id: "test-adapter"))
            try FileManager.default.removeItem(at: url)
            try FileManager.default.moveItem(at: saved, to: url)
        }
        try data(["id": "other"]).write(to: file)
        XCTAssertThrowsError(try ExternalAdapterVerification.load(root: root, id: "test-adapter"))
        XCTAssertThrowsError(try ExternalAdapterVerification.verifySignature(executable: executable, identifier: "com.example.adapter"))
    }

    @MainActor func testEnvironmentSanitizedAfterManifestMerge() {
        let env = AdapterHostSupervisor.childEnvironment(["PATH": "/bin:/usr/bin", "DYLD_INSERT_LIBRARIES": "bad", "PYTHONPATH": "bad"],
            additions: ["DYLD_LIBRARY_PATH": "bad", "PYTHONHOME": "bad", "CUSTOM": "ok"], home: URL(fileURLWithPath: "/home/test"))
        XCTAssertFalse(env.keys.contains { $0.hasPrefix("DYLD_") || $0.hasPrefix("PYTHON") })
        XCTAssertEqual(env["CUSTOM"], "ok")
        XCTAssertTrue(env["PATH"]?.hasSuffix("/bin:/usr/bin") == true)
    }

    @MainActor func testLifecycleAndStagedRestart() async throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let dir = root.appendingPathComponent("test-adapter")
        let current = dir.appendingPathComponent("current")
        try FileManager.default.createDirectory(at: current, withIntermediateDirectories: true,
            attributes: [.posixPermissions: 0o700])
        for url in [root, dir, current] { try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: url.path) }
        defer { try? FileManager.default.removeItem(at: root) }
        let file = dir.appendingPathComponent("manifest.json")
        try data(["enabled_by_default": true]).write(to: file)
        try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: file.path)
        let executable = current.appendingPathComponent("adapter")
        // First launch stages an update; next launch waits for the parent lifeline.
        let script = "#!/bin/sh\nif [ ! -f started ]; then touch started; exit 75; fi\necho $$ > pid\nexec /bin/cat > /dev/null\n"
        try Data(script.utf8).write(to: executable)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: executable.path)
        let suite = "ExternalAdapterTests.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        var checks = 0
        let host = AdapterHostSupervisor(root: root, defaults: defaults, verify: { _, _ in checks += 1 })
        defer { host.stopAll() }
        host.refresh()
        let pidFile = dir.appendingPathComponent("pid")
        for _ in 0..<100 {
            if FileManager.default.fileExists(atPath: pidFile.path) { break }
            try await Task.sleep(for: .milliseconds(20))
        }
        XCTAssertTrue(FileManager.default.fileExists(atPath: pidFile.path))
        XCTAssertGreaterThanOrEqual(checks, 3) // discovery, launch, staged-update launch
        XCTAssertTrue(host.adapters.first?.running == true)
        let pid = try XCTUnwrap(Int32(String(contentsOf: pidFile, encoding: .utf8).trimmingCharacters(in: .whitespacesAndNewlines)))
        host.stopAll()
        XCTAssertEqual(kill(pid, 0), -1)
        XCTAssertFalse(host.adapters.first?.running == true)
        let priorChecks = checks
        try await Task.sleep(for: .milliseconds(100))
        XCTAssertEqual(checks, priorChecks) // intentional stops never restart
        host.refresh()
        host.setEnabled(false, id: "test-adapter")
        XCTAssertFalse(host.adapters.first?.enabled == true)
        host.refresh()
        XCTAssertFalse(host.adapters.first?.running == true)
    }
}
