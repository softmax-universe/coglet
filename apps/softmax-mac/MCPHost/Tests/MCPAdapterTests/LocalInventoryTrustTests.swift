import Foundation
import XCTest
@testable import MCPHostCore
import MCPHostPlatform
#if os(macOS)
import Darwin
#endif

final class LocalInventoryTrustTests: MCPHostTestCase {
    func testEmptyInventoryRequiresNoLocalAuthority() throws {
        try LocalInventoryTrust.validate([])
    }

    func testPathWalkSplitsUTF8SeparatorsNotSwiftGraphemes() {
        let path = "/writable/\u{301}leaf"
        XCTAssertEqual(LocalInventoryTrust.pathComponents(path).map { Array($0.utf8) },
            [Array("writable".utf8), Array("\u{301}leaf".utf8)])
        XCTAssertTrue(LocalInventoryTrust.pathComponents(path).allSatisfy { !$0.utf8.contains(0x2f) })
    }

    #if os(macOS)
    private func configuration(_ path: String = "/usr/bin/true", artifacts: [LocalArtifactPin] = []) -> LocalServerConfiguration {
        .init(id: "fixture", executable: path, executableSHA256: "", artifacts: artifacts)
    }
    private func withDirectory(_ body: (URL) throws -> Void) throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("mcp-inventory-" + UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: false,
            attributes: [.posixPermissions: 0o700])
        defer { try? FileManager.default.removeItem(at: root) }
        try body(root)
    }
    private func chmod(_ clause: String, path: String) throws {
        let process = Process(); process.executableURL = URL(fileURLWithPath: "/bin/chmod")
        process.arguments = ["+a", clause, path]
        try process.run(); process.waitUntilExit()
        XCTAssertEqual(process.terminationStatus, 0)
        guard process.terminationStatus == 0 else { throw MCPFailure("unavailable", "ACL fixture failed") }
    }

    func testAdministratorControlledSystemFileAndArtifactAccepted() throws {
        try LocalInventoryTrust.validate([configuration(artifacts: [.init(path: "/usr/bin/false", sha256: "")])])
    }
    func testUserAttachedDiskImageIsNotATrustedBootVolume() throws {
        try withDirectory { root in
            let image = root.appendingPathComponent("inventory.dmg")
            let mount = root.appendingPathComponent("mounted")
            try FileManager.default.createDirectory(at: mount, withIntermediateDirectories: false)
            func run(_ args: [String]) throws {
                let process = Process(); process.executableURL = URL(fileURLWithPath: "/usr/bin/hdiutil")
                process.arguments = args
                process.standardOutput = FileHandle.nullDevice
                process.standardError = FileHandle.nullDevice
                process.standardInput = FileHandle.nullDevice
                try process.run()
                let end = ProcessInfo.processInfo.systemUptime + 30
                while process.isRunning && ProcessInfo.processInfo.systemUptime < end { usleep(10_000) }
                if process.isRunning {
                    process.terminate(); usleep(100_000)
                    if process.isRunning { kill(process.processIdentifier, SIGKILL) }
                }
                process.waitUntilExit()
                guard process.terminationStatus == 0 else { throw MCPFailure("unavailable", "disk-image fixture failed") }
            }
            try run(["create", "-size", "32m", "-fs", "HFS+", "-volname", "MCPInventoryFixture", image.path])
            try run(["attach", "-nobrowse", "-noautoopen", "-owners", "on", "-mountpoint", mount.path, image.path])
            defer { XCTAssertNoThrow(try run(["detach", mount.path])) }
            let descriptor = open(mount.path, O_RDONLY | O_DIRECTORY | O_CLOEXEC)
            XCTAssertGreaterThanOrEqual(descriptor, 0)
            guard descriptor >= 0 else { throw MCPFailure("unavailable") }
            defer { close(descriptor) }
            // Mount control is independent of apparent inode ownership/modes.
            // Even a root-owned read-only inode on this volume is untrusted.
            XCTAssertEqual(mcp_check_boot_volume(descriptor), EACCES)
        }
        XCTAssertNotEqual(mcp_check_boot_volume(-1), 0)
    }

    func testUserOwnedReadOnlyExecutableAndArtifactRefused() throws {
        try withDirectory { root in
            let copy = root.appendingPathComponent("true")
            try FileManager.default.copyItem(atPath: "/usr/bin/true", toPath: copy.path)
            XCTAssertEqual(Darwin.chmod(copy.path, 0o555), 0)
            XCTAssertThrowsError(try LocalInventoryTrust.validate([configuration(copy.path)]))
            XCTAssertThrowsError(try LocalInventoryTrust.validate([configuration(artifacts: [.init(path: copy.path, sha256: "")])]))
        }
    }
    func testMutableAliasAndNoncanonicalPathsRefused() throws {
        try withDirectory { root in
            let alias = root.appendingPathComponent("alias")
            try FileManager.default.createSymbolicLink(atPath: alias.path, withDestinationPath: "/usr/bin/true")
            for path in [alias.path, "/usr/bin/../bin/true", "/usr//bin/true", "/", "/usr/bin", "/usr/bin/missing-mcp-fixture", "/usr/bin/true\u{0}ignored", "relative"] {
                XCTAssertThrowsError(try LocalInventoryTrust.validate([configuration(path)]), path)
            }
        }
    }
    func testACLCheckAcceptsEmptyAndDenyOnlyButRejectsAllowMetadataAuthority() throws {
        try withDirectory { root in
            let file = root.appendingPathComponent("acl")
            try Data("fixture".utf8).write(to: file)
            XCTAssertEqual(Darwin.chmod(file.path, 0o400), 0)
            let descriptor = open(file.path, O_RDONLY | O_NOFOLLOW | O_CLOEXEC)
            XCTAssertGreaterThanOrEqual(descriptor, 0)
            guard descriptor >= 0 else { throw MCPFailure("unavailable") }
            defer { close(descriptor) }
            XCTAssertEqual(mcp_check_immutable_acl(descriptor), 0)
            try chmod("everyone deny delete", path: file.path)
            XCTAssertEqual(mcp_check_immutable_acl(descriptor), 0)
            try chmod("user:\(NSUserName()) allow writesecurity", path: file.path)
            // writesecurity is not ordinary write-data. access(W_OK) alone
            // cannot prove a file's ACL is immutable to this UID.
            XCTAssertEqual(access(file.path, W_OK), -1)
            XCTAssertEqual(mcp_check_immutable_acl(descriptor), EACCES)
        }
        XCTAssertNotEqual(mcp_check_immutable_acl(-1), 0)
    }
    #else
    func testNonemptyInventoryRefusedOffMacOS() throws {
        XCTAssertThrowsError(try LocalInventoryTrust.validate([
            .init(id: "fixture", executable: "/usr/bin/true", executableSHA256: "")]))
    }
    #endif
}
