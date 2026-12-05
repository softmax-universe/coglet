import XCTest
import Foundation
#if canImport(Darwin)
import Darwin
#else
import Glibc
#endif
@testable import MCPHostCore

/// Test the exact production posix_spawn path without a language runtime that
/// modifies environ on startup. Nothing is filtered from the observed output.
final class LocalSpawnEnvironmentTests: MCPHostTestCase {
    private func environment(_ input: [String: String]) throws -> [String] {
        let child = try LocalStdioSpawn.spawn(path: "/usr/bin/env", arguments: [], environment: input)
        defer { _ = close(child.stdinFD); _ = close(child.stdoutFD); _ = kill(child.pid, SIGKILL); var status: Int32 = 0; _ = waitpid(child.pid, &status, 0) }
        let deadline = ProcessInfo.processInfo.systemUptime + 5
        var bytes = Data(), buffer = [UInt8](repeating: 0, count: 4096)
        while true {
            guard ProcessInfo.processInfo.systemUptime < deadline else { throw MCPFailure("deadline_exceeded") }
            var ready = pollfd(fd: child.stdoutFD, events: Int16(POLLIN), revents: 0)
            if poll(&ready, 1, 100) <= 0 { continue }
            let count = read(child.stdoutFD, &buffer, buffer.count)
            if count == 0 { break }
            if count < 0 { if errno == EAGAIN || errno == EINTR { continue }; throw MCPFailure("unavailable") }
            bytes.append(contentsOf: buffer.prefix(count))
            guard bytes.count <= 65_536 else { throw MCPFailure("resource_exhausted") }
        }
        return String(decoding: bytes, as: UTF8.self).split(separator: "\n").map(String.init).sorted()
    }
    func testRawChildEnvironmentIsEmptyWithoutFiltering() throws {
        XCTAssertEqual(try environment([:]), [])
    }
    func testRawChildEnvironmentIsExactlyExplicitKeysAndValuesWithoutFiltering() throws {
        XCTAssertEqual(try environment(["ALPHA": "one", "ZED": "two words"]), ["ALPHA=one", "ZED=two words"])
    }
}
