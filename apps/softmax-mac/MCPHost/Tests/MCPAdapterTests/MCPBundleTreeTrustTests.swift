import Foundation
import XCTest
@testable import MCPHostCore

final class MCPBundleTreeTrustTests: MCPHostTestCase {
    #if os(macOS)
    func testProtectedSystemFrameworkWithVersionSymlinksAccepted() throws {
        // Exercise the real sealed framework layout, including Versions/Current
        // and resource aliases, not a user-owned fixture posing as immutable.
        let framework = URL(fileURLWithPath: "/System/Library/Frameworks/CreateML.framework")
        let verified = try MCPBundleTreeTrust.validate(framework)
        XCTAssertEqual(verified.path, framework.path)
        XCTAssertTrue(FileManager.default.fileExists(atPath: framework.appendingPathComponent("Versions/Current").path))
    }

    func testUserOwnedTreeAndAliasToProtectedFrameworkRefused() throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("mcp-bundle-" + UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(at: root) }
        let alias = root.appendingPathComponent("CreateML.framework")
        try FileManager.default.createSymbolicLink(atPath: alias.path,
            withDestinationPath: "/System/Library/Frameworks/CreateML.framework")
        XCTAssertThrowsError(try MCPBundleTreeTrust.validate(root))
        XCTAssertThrowsError(try MCPBundleTreeTrust.validate(alias))
    }

    func testPublicResourceChecksDistinguishDirectoryAndRegularFile() throws {
        XCTAssertNoThrow(try LocalInventoryTrust.validateDirectory(atPath: "/usr/bin"))
        XCTAssertNoThrow(try LocalInventoryTrust.validateFile(atPath: "/usr/bin/true"))
        XCTAssertThrowsError(try LocalInventoryTrust.validateDirectory(atPath: "/usr/bin/true"))
        XCTAssertThrowsError(try LocalInventoryTrust.validateFile(atPath: "/usr/bin"))
        XCTAssertThrowsError(try LocalInventoryTrust.validateDirectory(atPath: "/usr/bin/../bin"))
        XCTAssertNoThrow(try LocalInventoryTrust.validateDirectory(atPath: "/"))
        XCTAssertThrowsError(try LocalInventoryTrust.validateFile(atPath: "/"))
    }
    #else
    func testBundleAndResourceTrustRefusedOffMacOS() {
        XCTAssertThrowsError(try MCPBundleTreeTrust.validate(URL(fileURLWithPath: "/usr")))
        XCTAssertThrowsError(try LocalInventoryTrust.validateDirectory(atPath: "/usr"))
        XCTAssertThrowsError(try LocalInventoryTrust.validateFile(atPath: "/usr/bin/true"))
    }
    #endif
}
