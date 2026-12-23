import XCTest
import Foundation
@testable import MCPHostCore
import CogletSurface
import CogletTypes
#if canImport(Darwin)
import Darwin
#else
import Glibc
#endif

final class MCPInstalledContextTests: XCTestCase {
    private let coglet = "coglet:" + String(repeating: "a", count: 64)
    private let surface = "surface:" + String(repeating: "b", count: 64)
    private func put(_ value: Any, _ name: String, in root: URL) throws {
        let file = root.appendingPathComponent(name)
        try JSONSerialization.data(withJSONObject: value).write(to: file)
        XCTAssertEqual(chmod(file.path, 0o600), 0)
    }
    private func installation() throws -> URL {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("mcp-installed-" + UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: false)
        XCTAssertEqual(chmod(root.path, 0o700), 0)
        try put(["surface": surface, "permitted_coglets": [coglet]], "mcp-binding.json", in: root)
        try put(["surface": "surface:" + String(repeating: "c", count: 64), "permitted_coglets": [coglet]], "binding.json", in: root)
        try put(["surface": "surface:" + String(repeating: "d", count: 64), "permitted_coglets": [coglet]], "router_binding.json", in: root)
        try put(["setup": ["contract_profile": "surface-0.2", "manifest": ["id": coglet]]], "runtime.json", in: root)
        let store = try FileSurfaceLedger(directory: root.appendingPathComponent("mcp-surface"), newIdentity: true)
        try store.save(try initialHistory())
        return root
    }
    private func catalog() throws -> TrustedExtensionCatalog {
        let resources = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent().appendingPathComponent("../../spec/catalogs")
        let raw = try Data(contentsOf: resources.appendingPathComponent("mcp.catalog.v1.json"))
        let pin = try String(contentsOf: resources.appendingPathComponent("mcp.catalog.v1.sha256"), encoding: .utf8).trimmingCharacters(in: .whitespacesAndNewlines)
        return try TrustedExtensionCatalog(json: Array(raw), sha256: pin, contractProfile: .surface02)
    }
    private func initialHistory() throws -> [UInt8] {
        try CBORCodec.encodeProfile(.record([
            ("identity", .text(surface)), ("contract_profile", .text("surface-0.2")),
            ("catalog_pin", .text(try catalog().pin)), ("epoch", .unsigned(0)),
            ("work_epoch", .unsigned(0)), ("sequence", .unsigned(0)),
            ("killed", .boolean(false)), ("running", .boolean(false)), ("records", .map([]))
        ]))
    }
    private func openAndCloseSDK(_ installed: MCPInstalledContext) throws {
        let store = try MCPInstalledLedger(directory: installed.ledgerDirectory, expected: installed.ledgerIdentity)
        XCTAssertThrowsError(try MCPInstalledLedger(directory: installed.ledgerDirectory, expected: installed.ledgerIdentity))
        let catalog = try catalog()
        let backend = try MCPAdapterBackend(policy: MCPPolicy(pins: [], scrubber: SecretScrubber()), servers: [], confirm: { _, _, _ in false })
        let session = try SurfaceSession(identity: surface, boundCoglets: [coglet], operations: catalog.operations,
            store: store, backend: backend, contractProfile: .surface02, trustedCatalog: catalog,
            initialGrants: [], clock: { 0 })
        try session.close()
        XCTAssertGreaterThan(try store.load().count, 1)
    }
    func testActualSDKOpensInstalledLedgerAndRefusesConcurrentWriter() throws {
        let root = try installation(); defer { try? FileManager.default.removeItem(at: root) }
        try openAndCloseSDK(MCPInstalledContext.load(runtimeDirectory: root))
    }
    func testActualPythonInstallerHistoryOpensThroughProductionStoreAndSDK() throws {
        let root = try installation(); defer { try? FileManager.default.removeItem(at: root) }
        try FileManager.default.removeItem(at: root.appendingPathComponent("mcp-binding.json"))
        try FileManager.default.removeItem(at: root.appendingPathComponent("mcp-surface"))
        let tool = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent().appendingPathComponent("tools/provision_mcp_identity.py")
        let child = Process()
        child.executableURL = URL(fileURLWithPath: "/usr/bin/python3")
        child.arguments = [tool.path, "--runtime-directory", root.path, "--surface", surface]
        child.standardOutput = FileHandle.nullDevice
        try child.run(); child.waitUntilExit()
        XCTAssertEqual(child.terminationStatus, 0)
        try openAndCloseSDK(MCPInstalledContext.load(runtimeDirectory: root))
    }
    func testLedgerReplacementDuringNativeReviewOrBeforeActualOpenRefuses() throws {
        let root = try installation(); defer { try? FileManager.default.removeItem(at: root) }
        let reviewed = try MCPInstalledContext.load(runtimeDirectory: root)
        let file = reviewed.ledgerDirectory.appendingPathComponent("ledger.cbor")
        try FileManager.default.removeItem(at: file)
        try Data(try initialHistory()).write(to: file)
        XCTAssertEqual(chmod(file.path, 0o600), 0)
        XCTAssertNotEqual(try MCPInstalledContext.load(runtimeDirectory: root), reviewed)
        XCTAssertThrowsError(try MCPInstalledLedger(directory: reviewed.ledgerDirectory, expected: reviewed.ledgerIdentity))
        try Data([0xa0]).write(to: file)
        XCTAssertThrowsError(try MCPInstalledContext.load(runtimeDirectory: root))
        try FileManager.default.removeItem(at: file)
        XCTAssertEqual(mkfifo(file.path, 0o600), 0)
        XCTAssertThrowsError(try MCPInstalledLedger(directory: reviewed.ledgerDirectory, expected: reviewed.ledgerIdentity))
    }
    func testHeldLedgerDescriptorNeverFollowsSubstitutedHistory() throws {
        let root = try installation(); defer { try? FileManager.default.removeItem(at: root) }
        let reviewed = try MCPInstalledContext.load(runtimeDirectory: root)
        let store = try MCPInstalledLedger(directory: reviewed.ledgerDirectory, expected: reviewed.ledgerIdentity)
        let prior = try store.load()
        let file = reviewed.ledgerDirectory.appendingPathComponent("ledger.cbor")
        try FileManager.default.moveItem(at: file, to: reviewed.ledgerDirectory.appendingPathComponent("original"))
        XCTAssertEqual(mkfifo(file.path, 0o600), 0)
        // Renaming changes ctime, so mutation is refused rather than read through
        // the new FIFO or accepted as an unchanged reviewed ledger.
        XCTAssertThrowsError(try store.load())
        XCTAssertThrowsError(try store.save(prior))
    }
    func testInstalledActualSingletonIdentityAndLedgerAreReusedWithoutReset() throws {
        let root = try installation(); defer { try? FileManager.default.removeItem(at: root) }
        let first = try MCPInstalledContext.load(runtimeDirectory: root)
        XCTAssertEqual(first.surface, surface); XCTAssertEqual(first.coglet, coglet)
        let ledger = try FileSurfaceLedger(directory: first.ledgerDirectory, newIdentity: false)
        let prior = try ledger.load()
        XCTAssertEqual(try MCPInstalledContext.load(runtimeDirectory: root), first)
        XCTAssertEqual(try ledger.load(), prior)
        XCTAssertThrowsError(try FileSurfaceLedger(directory: first.ledgerDirectory, newIdentity: true))
    }
    func testMissingHistoryNeverCreatesBlankHistoryOrNewDirectory() throws {
        let root = try installation(); defer { try? FileManager.default.removeItem(at: root) }
        let history = root.appendingPathComponent("mcp-surface/ledger.cbor")
        try FileManager.default.removeItem(at: history)
        XCTAssertThrowsError(try MCPInstalledContext.load(runtimeDirectory: root))
        XCTAssertFalse(FileManager.default.fileExists(atPath: history.path))
        try FileManager.default.removeItem(at: root.appendingPathComponent("mcp-surface"))
        XCTAssertThrowsError(try MCPInstalledContext.load(runtimeDirectory: root))
        XCTAssertFalse(FileManager.default.fileExists(atPath: root.appendingPathComponent("mcp-surface").path))
    }
    func testMismatchedPlaceholderMultiOwnerAndCollidingBindingsRefuse() throws {
        let root = try installation(); defer { try? FileManager.default.removeItem(at: root) }
        for binding: [String: Any] in [
            ["surface": "softmax.mcp", "permitted_coglets": [coglet]],
            ["surface": surface, "permitted_coglets": ["softmax.local"]],
            ["surface": surface, "permitted_coglets": [coglet, coglet]],
            ["surface": surface, "permitted_coglets": ["coglet:" + String(repeating: "f", count: 64)]],
            ["surface": "surface:" + String(repeating: "c", count: 64), "permitted_coglets": [coglet]],
            ["surface": "surface:" + String(repeating: "d", count: 64), "permitted_coglets": [coglet]],
            ["surface": surface, "permitted_coglets": [coglet], "grants": ["mcp.write_call"]]
        ] {
            try put(binding, "mcp-binding.json", in: root)
            XCTAssertThrowsError(try MCPInstalledContext.load(runtimeDirectory: root))
        }
    }
    func testExpectedMcpPinRequiresTheExactInstalledBytes() throws {
        let root = try installation(); defer { try? FileManager.default.removeItem(at: root) }
        let resources = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent().appendingPathComponent("../../spec/catalogs")
        let raw = try String(contentsOf: resources.appendingPathComponent("mcp.catalog.v1.json"), encoding: .utf8)
        let pin = try catalog().pin
        XCTAssertThrowsError(try MCPInstalledContext.load(runtimeDirectory: root, expectedCatalogPin: pin))
        let setup: [String: Any] = ["contract_profile": "surface-0.2", "manifest": ["id": coglet]]
        try put(["setup": setup, "trusted_extension_catalogs": [["json": raw, "sha256": pin]]] as [String: Any], "runtime.json", in: root)
        XCTAssertEqual(try MCPInstalledContext.load(runtimeDirectory: root, expectedCatalogPin: pin).coglet, coglet)
        try put(["setup": setup, "trusted_extension_catalogs": [["json": raw + " ", "sha256": pin]]] as [String: Any], "runtime.json", in: root)
        XCTAssertThrowsError(try MCPInstalledContext.load(runtimeDirectory: root, expectedCatalogPin: pin))
    }
    func testWrongProfileAndChangedInstalledOwnerRefuse() throws {
        let root = try installation(); defer { try? FileManager.default.removeItem(at: root) }
        for setup: [String: Any] in [
            ["contract_profile": "surface-0.1", "manifest": ["id": coglet]],
            ["contract_profile": "surface-0.2", "manifest": ["id": "coglet:" + String(repeating: "f", count: 64)]]
        ] {
            try put(["setup": setup], "runtime.json", in: root)
            XCTAssertThrowsError(try MCPInstalledContext.load(runtimeDirectory: root))
        }
    }
    func testSymlinksHardlinksSpecialFilesAndUnsafeModesRefuse() throws {
        for name in ["mcp-binding.json", "runtime.json", "binding.json", "router_binding.json", "mcp-surface/ledger.cbor"] {
            let root = try installation(); defer { try? FileManager.default.removeItem(at: root) }
            let file = root.appendingPathComponent(name)
            let original = root.appendingPathComponent("saved")
            try FileManager.default.moveItem(at: file, to: original)
            try FileManager.default.createSymbolicLink(at: file, withDestinationURL: original)
            XCTAssertThrowsError(try MCPInstalledContext.load(runtimeDirectory: root))
            try FileManager.default.removeItem(at: file)
            XCTAssertEqual(link(original.path, file.path), 0)
            XCTAssertThrowsError(try MCPInstalledContext.load(runtimeDirectory: root))
            try FileManager.default.removeItem(at: file)
            XCTAssertEqual(mkfifo(file.path, 0o600), 0)
            XCTAssertThrowsError(try MCPInstalledContext.load(runtimeDirectory: root))
            try FileManager.default.removeItem(at: file)
            try FileManager.default.moveItem(at: original, to: file)
            XCTAssertEqual(chmod(file.path, 0o644), 0)
            XCTAssertThrowsError(try MCPInstalledContext.load(runtimeDirectory: root))
        }
    }
    func testLedgerDirectoryAndRootSymlinkOrUnsafeModeRefuse() throws {
        let root = try installation(); defer { try? FileManager.default.removeItem(at: root) }
        let directory = root.appendingPathComponent("mcp-surface"), saved = root.appendingPathComponent("saved")
        try FileManager.default.moveItem(at: directory, to: saved)
        try FileManager.default.createSymbolicLink(at: directory, withDestinationURL: saved)
        XCTAssertThrowsError(try MCPInstalledContext.load(runtimeDirectory: root))
        try FileManager.default.removeItem(at: directory)
        try FileManager.default.moveItem(at: saved, to: directory)
        XCTAssertEqual(chmod(directory.path, 0o755), 0)
        XCTAssertThrowsError(try MCPInstalledContext.load(runtimeDirectory: root))
        XCTAssertEqual(chmod(directory.path, 0o700), 0)
        XCTAssertEqual(chmod(root.path, 0o755), 0)
        XCTAssertThrowsError(try MCPInstalledContext.load(runtimeDirectory: root))
    }
    func testFiniteOperationSelectionIsReadOnlyByDefaultAndWriteExplicit() throws {
        let read = try MCPAppOperationSelection(allowWrites: false)
        XCTAssertEqual(read.operations, ["mcp.accounts", "mcp.call", "mcp.catalog", "mcp.catalog_changed"])
        XCTAssertEqual(read.expires, 300_000_000)
        let write = try MCPAppOperationSelection(allowWrites: true, lifetimeSeconds: 1)
        XCTAssertEqual(write.operations, read.operations + ["mcp.write_call"])
        XCTAssertEqual(write.expires, 1_000_000)
        for seconds: UInt64 in [0, 301, UInt64.max] {
            XCTAssertThrowsError(try MCPAppOperationSelection(allowWrites: true, lifetimeSeconds: seconds))
        }
    }
}
