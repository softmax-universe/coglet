import XCTest
import Foundation
@testable import CogletSurface
#if canImport(Darwin)
import Darwin
#else
import Glibc
#endif

final class SocketListenerOwnershipTests: XCTestCase {
    private func fixture() throws -> String {
        // Keep Unix socket paths below Darwin's sockaddr_un limit.
        let root = "/tmp/sl-" + UUID().uuidString
        try FileManager.default.createDirectory(atPath: root, withIntermediateDirectories: false)
        addTeardownBlock { try? FileManager.default.removeItem(atPath: root) }
        return root
    }

    private func assertConnects(_ listener: SurfaceSocketListener, at path: String? = nil,
                                file: StaticString = #filePath, line: UInt = #line) throws {
#if canImport(Darwin)
        let fd = socket(AF_UNIX, SOCK_STREAM, 0)
#else
        let fd = socket(AF_UNIX, Int32(SOCK_STREAM.rawValue), 0)
#endif
        XCTAssertGreaterThanOrEqual(fd, 0, file: file, line: line)
        guard fd >= 0 else { return }
        defer {
#if canImport(Darwin)
            _ = Darwin.close(fd)
#else
            _ = Glibc.close(fd)
#endif
        }
        var address = sockaddr_un()
        address.sun_family = sa_family_t(AF_UNIX)
        let bytes = Array((path ?? listener.path).utf8) + [0]
        withUnsafeMutableBytes(of: &address.sun_path) { $0.copyBytes(from: bytes) }
        let result = withUnsafePointer(to: &address) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                connect(fd, $0, socklen_t(MemoryLayout<sockaddr_un>.size))
            }
        }
        XCTAssertEqual(result, 0, "connect errno=\(errno)", file: file, line: line)
        guard result == 0 else { return }
        let accepted = try listener.acceptConnection()
        XCTAssertNotNil(accepted, file: file, line: line)
        accepted?.close()
    }

    func testReplacementDirectoryListenerSurvivesAndConnectsAfterOldClose() throws {
        let root = try fixture()
        let directory = root + "/service"
        let old = try SurfaceSocketListener(directory: directory, runtimeUID: getuid())
        try FileManager.default.moveItem(atPath: directory, toPath: root + "/moved")
        let replacement = try SurfaceSocketListener(directory: directory, runtimeUID: getuid())
        defer { replacement.close() }
        old.close()
        XCTAssertTrue(FileManager.default.fileExists(atPath: replacement.path))
        try assertConnects(replacement)
    }

    func testSocketOnlyReplacementSurvives() throws {
        let root = try fixture()
        let old = try SurfaceSocketListener(directory: root + "/service", runtimeUID: getuid())
        let replacement = try SurfaceSocketListener(directory: root + "/other", runtimeUID: getuid())
        defer { replacement.close() }
        XCTAssertEqual(unlink(old.path), 0)
        XCTAssertEqual(rename(replacement.path, old.path), 0)
        old.close()
        XCTAssertTrue(FileManager.default.fileExists(atPath: old.path))
        // The replacement listener is bound to the inode now at the old pathname.
        try assertConnects(replacement, at: old.path)
    }

    func testOrdinaryCleanupAndPermissions() throws {
        let root = try fixture()
        let directory = root + "/service"
        let listener = try SurfaceSocketListener(directory: directory, runtimeUID: getuid())
        var directoryStat = stat(), socketStat = stat()
        XCTAssertEqual(lstat(directory, &directoryStat), 0)
        XCTAssertEqual(lstat(listener.path, &socketStat), 0)
        XCTAssertEqual(directoryStat.st_mode & 0o777, 0o700)
        XCTAssertEqual(socketStat.st_mode & 0o777, 0o600)
        try assertConnects(listener)
        listener.close()
        XCTAssertFalse(FileManager.default.fileExists(atPath: listener.path))
        XCTAssertFalse(FileManager.default.fileExists(atPath: directory))
        XCTAssertThrowsError(try listener.acceptConnection())
    }

    func testRepeatedCloseAndDeinitPreserveNewListener() throws {
        let root = try fixture()
        let directory = root + "/service"
        var old: SurfaceSocketListener? = try SurfaceSocketListener(directory: directory, runtimeUID: getuid())
        old?.close()
        let replacement = try SurfaceSocketListener(directory: directory, runtimeUID: getuid())
        defer { replacement.close() }
        old?.close()
        old = nil
        try assertConnects(replacement)
    }

    func testFailedConstructionPreservesExistingArtifacts() throws {
        let root = try fixture()
        let directory = root + "/service"
        let existing = try SurfaceSocketListener(directory: directory, runtimeUID: getuid())
        defer { existing.close() }
        XCTAssertThrowsError(try SurfaceSocketListener(directory: directory, runtimeUID: getuid()))
        try assertConnects(existing)
        let file = root + "/file"
        try Data("keep".utf8).write(to: URL(fileURLWithPath: file))
        XCTAssertThrowsError(try SurfaceSocketListener(directory: file, runtimeUID: getuid()))
        XCTAssertEqual(try String(contentsOfFile: file, encoding: .utf8), "keep")
        let link = root + "/link"
        XCTAssertEqual(symlink(directory, link), 0)
        XCTAssertThrowsError(try SurfaceSocketListener(directory: link, runtimeUID: getuid()))
        var info = stat()
        XCTAssertEqual(lstat(link, &info), 0)
        XCTAssertEqual(info.st_mode & mode_t(S_IFMT), mode_t(S_IFLNK))
    }

    func testFailedConstructionAfterMkdirCleansOwnedDirectory() throws {
        let root = try fixture()
        let directory = root + "/" + String(repeating: "x", count: 100)
        XCTAssertThrowsError(try SurfaceSocketListener(directory: directory, runtimeUID: getuid()))
        XCTAssertFalse(FileManager.default.fileExists(atPath: directory))
    }
}
