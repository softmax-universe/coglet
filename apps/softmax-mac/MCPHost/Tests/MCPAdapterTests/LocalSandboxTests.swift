import Foundation
import XCTest
@testable import MCPHostCore
import MCPHostPlatform
#if os(macOS)
import Darwin

/// Native enforcement tests: the same C fixture first succeeds without
/// containment, then reports EPERM/EACCES under the PUBLIC production supervisor.
/// A timeout, missing library/endpoint, or broken fixture is not a denial proof.
final class LocalSandboxTests: MCPHostTestCase {
    private var root: URL!
    private var executable: URL!
    private var secret: URL!
    private var pins: URL!
    private var library: URL!
    private var socketPath = ""
    private var tcp: Int32 = -1
    private var uds: Int32 = -1
    private var port: UInt16 = 0

    override func setUpWithError() throws {
        root = FileManager.default.temporaryDirectory.appendingPathComponent("mcp-sb-" + UUID().uuidString.prefix(6))
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: false,
                                               attributes: [.posixPermissions: 0o700])
        executable = root.appendingPathComponent("server-\"\n(allow default)")
        secret = root.appendingPathComponent("secret")
        pins = root.appendingPathComponent("mcp-pins.json")
        library = root.appendingPathComponent("unpinned.dylib")
        try Data("not-a-leased-secret".utf8).write(to: secret)
        try Data("host-policy".utf8).write(to: pins)
        let source = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("Fixtures/native_sandbox_server.c")
        try compile(["-Wall", "-Wextra", "-Werror", source.path, "-o", executable.path])
        let libSource = root.appendingPathComponent("library.c")
        try Data("int mcp_fixture(void) { return 1; }\n".utf8).write(to: libSource)
        try compile(["-dynamiclib", libSource.path, "-o", library.path])
        tcp = socket(AF_INET, SOCK_STREAM, 0)
        XCTAssertGreaterThanOrEqual(tcp, 0)
        var inet = sockaddr_in(); inet.sin_family = sa_family_t(AF_INET)
        inet.sin_addr.s_addr = inet_addr("127.0.0.1")
        let bound = withUnsafePointer(to: &inet) { ptr in
            ptr.withMemoryRebound(to: sockaddr.self, capacity: 1) { Darwin.bind(tcp, $0, socklen_t(MemoryLayout<sockaddr_in>.size)) }
        }
        XCTAssertEqual(bound, 0); XCTAssertEqual(listen(tcp, 16), 0)
        var size = socklen_t(MemoryLayout<sockaddr_in>.size)
        let got = withUnsafeMutablePointer(to: &inet) { ptr in
            ptr.withMemoryRebound(to: sockaddr.self, capacity: 1) { getsockname(tcp, $0, &size) }
        }
        XCTAssertEqual(got, 0); port = UInt16(bigEndian: inet.sin_port)
        uds = socket(AF_UNIX, SOCK_STREAM, 0)
        XCTAssertGreaterThanOrEqual(uds, 0)
        socketPath = root.appendingPathComponent("s").path
        var unix = sockaddr_un(); unix.sun_family = sa_family_t(AF_UNIX)
        let bytes = Array(socketPath.utf8) + [UInt8(0)]
        guard bytes.count <= MemoryLayout.size(ofValue: unix.sun_path) else { throw MCPFailure("invalid_argument", "fixture UDS path too long") }
        withUnsafeMutableBytes(of: &unix.sun_path) { $0.copyBytes(from: bytes) }
        let unixBound = withUnsafePointer(to: &unix) { ptr in
            ptr.withMemoryRebound(to: sockaddr.self, capacity: 1) { Darwin.bind(uds, $0, socklen_t(MemoryLayout<sockaddr_un>.size)) }
        }
        XCTAssertEqual(unixBound, 0); XCTAssertEqual(listen(uds, 16), 0)
    }

    override func tearDownWithError() throws {
        if tcp >= 0 { close(tcp) }; if uds >= 0 { close(uds) }
        if let root { try? FileManager.default.removeItem(at: root) }
    }

    private func compile(_ arguments: [String]) throws {
        let process = Process(); process.executableURL = URL(fileURLWithPath: "/usr/bin/clang")
        process.arguments = arguments; try process.run(); process.waitUntilExit()
        XCTAssertEqual(process.terminationStatus, 0)
        guard process.terminationStatus == 0 else { throw MCPFailure("unavailable", "native fixture compilation failed") }
    }
    private func configuration() throws -> LocalServerConfiguration {
        .init(id: "sandbox", executable: executable.path,
              arguments: [secret.path, pins.path, root.appendingPathComponent("renamed").path,
                          library.path, String(getpid()), String(port), socketPath],
              executableSHA256: try LocalStdioHash.sha256Hex(ofFileAt: executable.path))
    }
    private func probe(_ supervisor: LocalStdioSupervisor, pinLibrary: Bool = false) throws -> [String: Any] {
        var config = try configuration()
        if pinLibrary { config.artifacts = [.init(path: library.path, sha256: try LocalStdioHash.sha256Hex(ofFileAt: library.path))] }
        _ = try supervisor.request(configuration: config, method: "tools/list", params: Data(), timeout: 10)
        let bytes = try supervisor.request(configuration: config, method: "tools/call",
            params: Data(#"{"name":"probe","arguments":{}}"#.utf8), timeout: 10)
        return try XCTUnwrap(JSONSerialization.jsonObject(with: bytes) as? [String: Any])
    }
    private func waitGone(_ pid: Int32) {
        let end = ProcessInfo.processInfo.systemUptime + 5
        while kill(pid, 0) == 0 && ProcessInfo.processInfo.systemUptime < end { usleep(1000) }
        XCTAssertEqual(kill(pid, 0), -1); XCTAssertEqual(errno, ESRCH)
    }

    func testActualNativeChildCannotReadWriteRenameLoadSignalConnectOrSpawn() throws {
        let unrestricted = LocalStdioSupervisor(unconfinedForTesting: true)
        let baseline = try probe(unrestricted)
        unrestricted.stopAll()
        for key in ["read_denied", "write_denied", "rename_denied", "library_denied", "library_read_denied", "signal_denied", "tcp_denied", "uds_denied", "fork_denied", "spawn_denied", "self_spawn_denied"] {
            XCTAssertEqual(baseline[key] as? Bool, false, "fixture prerequisite failed: \(key)")
        }
        try Data("host-policy".utf8).write(to: pins)
        // No internal bypass argument: this is the public production initializer.
        let confined = LocalStdioSupervisor(); defer { confined.stopAll() }
        let result = try probe(confined)
        for key in baseline.keys where key != "pid" {
            XCTAssertEqual(result[key] as? Bool, true, "sandbox did not deny \(key)")
        }
        XCTAssertEqual(try String(contentsOf: pins, encoding: .utf8), "host-policy")
        XCTAssertEqual(try String(contentsOf: secret, encoding: .utf8), "not-a-leased-secret")
        XCTAssertFalse(FileManager.default.fileExists(atPath: root.appendingPathComponent("renamed").path))
    }

    private func withMachMarkers(seedRegistered: Bool, _ body: () throws -> Void) throws {
        // Install real parent capabilities, rather than mistaking an already
        // empty exception/registered-port table for successful isolation. The
        // test library restores exact prior task state even if a request throws.
        let fixture = root.appendingPathComponent("mach-fixture.dylib")
        let fixtureSource = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("Fixtures/native_mach_fixture.c")
        try compile(["-Wall", "-Wextra", "-Werror", "-dynamiclib", fixtureSource.path, "-o", fixture.path])
        let handle = try XCTUnwrap(dlopen(fixture.path, RTLD_NOW | RTLD_LOCAL))
        defer { dlclose(handle) }
        typealias Install = @convention(c) (Int32) -> UnsafeMutableRawPointer?
        typealias Restore = @convention(c) (UnsafeMutableRawPointer?) -> Void
        let install = unsafeBitCast(try XCTUnwrap(dlsym(handle, "mcp_mach_fixture_install")), to: Install.self)
        let restore = unsafeBitCast(try XCTUnwrap(dlsym(handle, "mcp_mach_fixture_restore")), to: Restore.self)
        let state = try XCTUnwrap(install(seedRegistered ? 1 : 0))
        defer { restore(state) }
        try body()
    }

    func testChildDoesNotInheritBootstrapOrExceptionHandlers() throws {
        try withMachMarkers(seedRegistered: false) {
            // A normal exec inherits a live launchd bootstrap send right. Require
            // that positive prerequisite so NULL is not an accidentally empty host.
            let baselineProcess = Process(), baselineOutput = Pipe()
            baselineProcess.executableURL = executable
            baselineProcess.arguments = ["--mach-once"]
            baselineProcess.standardOutput = baselineOutput
            try baselineProcess.run()
            let baselineData = baselineOutput.fileHandleForReading.readDataToEndOfFile()
            baselineProcess.waitUntilExit()
            XCTAssertEqual(baselineProcess.terminationStatus, 0)
            let baseline = try XCTUnwrap(JSONSerialization.jsonObject(with: baselineData) as? [String: Any])
            XCTAssertEqual(baseline["bootstrap_rc"] as? Int, 0)
            XCTAssertEqual(baseline["bootstrap_null"] as? Bool, false)
            XCTAssertEqual(baseline["exception_rc"] as? Int, 0)
            XCTAssertEqual(baseline["exceptions_null"] as? Bool, false)

            let supervisor = LocalStdioSupervisor(); defer { supervisor.stopAll() }
            var config = try configuration(); config.arguments = ["--mach"]
            let bytes = try supervisor.request(configuration: config, method: "tools/call",
                params: Data(#"{"name":"probe","arguments":{}}"#.utf8), timeout: 10)
            let result = try XCTUnwrap(JSONSerialization.jsonObject(with: bytes) as? [String: Any])
            // A denied inspection is NOT evidence that inherited rights were reset.
            XCTAssertEqual(result["bootstrap_rc"] as? Int, 0)
            XCTAssertEqual(result["bootstrap_null"] as? Bool, true)
            XCTAssertEqual(result["exception_rc"] as? Int, 0)
            XCTAssertEqual(result["exceptions_null"] as? Bool, true)
            XCTAssertEqual(result["registered_rc"] as? Int, 0)
            XCTAssertEqual(result["registered_null"] as? Bool, true)
        }
    }

    func testRegisteredMachRightRefusesSpawnUntilExplicitHostPreparation() throws {
        try withMachMarkers(seedRegistered: true) {
            XCTAssertEqual(mcp_spawn_check_registered_ports(), EACCES)
            let ordinary = Process(), output = Pipe()
            ordinary.executableURL = executable; ordinary.arguments = ["--mach-once"]
            ordinary.standardOutput = output
            try ordinary.run()
            let baselineData = output.fileHandleForReading.readDataToEndOfFile()
            ordinary.waitUntilExit()
            XCTAssertEqual(ordinary.terminationStatus, 0)
            let baseline = try XCTUnwrap(JSONSerialization.jsonObject(with: baselineData) as? [String: Any])
            XCTAssertEqual(baseline["registered_rc"] as? Int, 0)
            XCTAssertEqual(baseline["registered_null"] as? Bool, false)
            let supervisor = LocalStdioSupervisor(); defer { supervisor.stopAll() }
            var config = try configuration(); config.arguments = ["--mach"]
            XCTAssertThrowsError(try supervisor.request(configuration: config, method: "tools/list", params: Data(), timeout: 10)) {
                XCTAssertEqual($0 as? LocalStdioError, .spawnFailed(errno: EACCES))
            }
            XCTAssertTrue(supervisor.runningServerIDs.isEmpty)
            // This irreversible reset is for the dedicated helper's startup,
            // not performed temporarily by the supervisor. The test fixture
            // restores its own original task state after this closure returns.
            XCTAssertEqual(mcp_host_drop_registered_ports(), 0)
            XCTAssertEqual(mcp_spawn_check_registered_ports(), 0)
            let bytes = try supervisor.request(configuration: config, method: "tools/call",
                params: Data(#"{"name":"probe","arguments":{}}"#.utf8), timeout: 10)
            let result = try XCTUnwrap(JSONSerialization.jsonObject(with: bytes) as? [String: Any])
            XCTAssertEqual(result["registered_rc"] as? Int, 0)
            XCTAssertEqual(result["registered_null"] as? Bool, true)
        }
    }

    func testReadablePinnedDylibStillCannotMapExecutableCode() throws {
        let supervisor = LocalStdioSupervisor(); defer { supervisor.stopAll() }
        let result = try probe(supervisor, pinLibrary: true)
        XCTAssertEqual(result["library_read_denied"] as? Bool, false)
        XCTAssertEqual(result["library_denied"] as? Bool, true)
    }

    func testConfinedChildIsReapedOnIdleAndStop() throws {
        let supervisor = LocalStdioSupervisor(idleSeconds: 0.1)
        let first = try XCTUnwrap(probe(supervisor)["pid"] as? Int32)
        waitGone(first)
        let second = try XCTUnwrap(probe(supervisor)["pid"] as? Int32)
        XCTAssertNotEqual(first, second)
        supervisor.stopAll(); waitGone(second)
    }

    func testConfinedChildIsReapedOnDeinit() throws {
        var supervisor: LocalStdioSupervisor? = LocalStdioSupervisor()
        let first = try XCTUnwrap(probe(try XCTUnwrap(supervisor))["pid"] as? Int32)
        supervisor = nil; waitGone(first)
    }
}
#else
final class LocalSandboxTests: MCPHostTestCase {
    func testRequiredContainmentFailsClosedOffMacOS() throws {
        let configuration = LocalServerConfiguration(id: "sandbox", executable: "/bin/sh", executableSHA256: "")
        XCTAssertThrowsError(try LocalStdioSandbox.command(for: configuration))
    }
}
#endif

final class LocalSandboxProfileTests: MCPHostTestCase {
    func testProfileParametersCannotInjectRulesOrGrantArtifactCodeMapping() throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("mcp-profile-" + UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(at: root) }
        let path = root.appendingPathComponent("server-\"\n(allow default)").path
        let artifact = root.appendingPathComponent("artifact-\"\n(allow default)").path
        try Data().write(to: URL(fileURLWithPath: path))
        try Data().write(to: URL(fileURLWithPath: artifact))
        let config = LocalServerConfiguration(id: "sandbox", executable: path, arguments: ["-p", "(allow default)"],
            executableSHA256: "", artifacts: [.init(path: artifact, sha256: "")])
        let command = try LocalStdioSandbox.macOSCommand(for: config)
        let profileIndex = try XCTUnwrap(command.arguments.firstIndex(of: "-p"))
        let profile = command.arguments[profileIndex + 1]
        XCTAssertFalse(profile.contains("(allow default)"))
        XCTAssertTrue(command.arguments.contains { $0.hasPrefix("MCP_EXECUTABLE=") && $0.hasSuffix("/server-\"\n(allow default)") })
        XCTAssertTrue(command.arguments.contains { $0.hasPrefix("MCP_ARTIFACT_0=") && $0.hasSuffix("/artifact-\"\n(allow default)") })
        XCTAssertEqual(Array(command.arguments.suffix(2)), config.arguments)
        let mapping = try XCTUnwrap(profile.range(of: "(allow file-map-executable"))
        XCTAssertFalse(profile[mapping.lowerBound...].contains("MCP_ARTIFACT"))
    }
}
