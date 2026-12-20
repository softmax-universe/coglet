import Foundation
import XCTest

final class SocketPeerTests: XCTestCase {
#if os(macOS)
    func testNativeReciprocalSocketOwnershipAndRetainedDescriptor() throws {
        // Use a single-threaded native process for the fork/descriptor proof.
        try runNativeFixture(compiler: "/usr/bin/clang")
    }
#elseif os(Linux)
    func testLinuxSocketOwnershipFailsClosed() throws {
        try runNativeFixture(compiler: "/usr/bin/cc")
    }
#endif

    private func runNativeFixture(compiler: String) throws {
        let tests = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
        let platform = tests.deletingLastPathComponent().appendingPathComponent("Sources/MCPHostPlatform")
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("mcp-peer-" + UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(at: root) }
        let probe = root.appendingPathComponent("socket-peer")

        let build = Process()
        build.executableURL = URL(fileURLWithPath: compiler)
        build.arguments = [
            "-Wall", "-Wextra", "-Werror", "-I", platform.appendingPathComponent("include").path,
            platform.appendingPathComponent("SocketPeer.c").path,
            tests.appendingPathComponent("Fixtures/native_socket_peer.c").path, "-o", probe.path
        ]
        try build.run()
        build.waitUntilExit()
        XCTAssertEqual(build.terminationReason, .exit)
        XCTAssertEqual(build.terminationStatus, 0)
        guard build.terminationReason == .exit, build.terminationStatus == 0 else { return }

        let fixture = Process()
        fixture.executableURL = probe
        try fixture.run()
        fixture.waitUntilExit()
        XCTAssertEqual(fixture.terminationReason, .exit)
        XCTAssertEqual(fixture.terminationStatus, 0)
    }
}
