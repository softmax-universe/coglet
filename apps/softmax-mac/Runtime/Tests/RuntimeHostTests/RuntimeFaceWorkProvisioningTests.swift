import Foundation
import XCTest
import struct SoftmaxAppSurface.FaceWorkProvisioning
@testable import SoftmaxRuntime

/// Negative startup tests: no helper or guest fixture can stand in for an
/// independently installed authenticated router/executor service.
final class RuntimeFaceWorkProvisioningTests: XCTestCase {
    @MainActor func testConfiguredWorkRefusesBeforeLaunchingAnyHelper() async throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("face-work-refusal-" + UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        addTeardownBlock { try? FileManager.default.removeItem(at: root) }
        let owner = "coglet:" + String(repeating: "a", count: 64)
        let speech = "surface:" + String(repeating: "b", count: 64)
        let router = "surface:" + String(repeating: "c", count: 64)
        let executor = "coglet:" + String(repeating: "d", count: 64)
        let work: [String: Any] = ["catalog_sha256": FaceWorkProvisioning.catalogPin,
            "speech_source": speech, "router_source": router, "executor": executor, "timeout_us": 1_000_000]
        let workBytes = try JSONSerialization.data(withJSONObject: work)
        let repository = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        let catalog = try String(contentsOf: repository.appendingPathComponent("spec/catalogs/intent.catalog.v1.json"), encoding: .utf8)
        // No Wasm, WAL or surface ledger is provisioned: the missing backend must
        // be rejected before the helper can read or create any of those artifacts.
        let setup: [String: Any] = ["manifest": ["id": owner,
            "subscriptions": ["intent.report", "speech.work_intent", "speech.work_done"],
            "required_capabilities": ["intent.request", "intent.cancel", "speech.work_result", "speech.work_state"],
            "exclusive_outputs": [String]()],
            "initial_files": [FaceWorkProvisioning.path: workBytes.map { String(format: "%02x", $0) }.joined()]]
        let configuration: [String: Any] = ["wal": root.appendingPathComponent("state.wal").path, "setup": setup,
            "trusted_extension_catalog": ["json": catalog, "sha256": FaceWorkProvisioning.catalogPin]]
        try JSONSerialization.data(withJSONObject: configuration).write(to: root.appendingPathComponent("runtime.json"))
        try JSONSerialization.data(withJSONObject: ["surface": speech, "permitted_coglets": [owner]])
            .write(to: root.appendingPathComponent("binding.json"))
        let host = RuntimeHost(directory: root)
        addTeardownBlock { @MainActor in await host.stop() }
        await host.start()
        XCTAssertEqual(host.state, .error)
        XCTAssertTrue(host.errorMessage?.contains("separately authenticated router service and authorized executor") == true,
            host.errorMessage ?? "missing concrete startup failure")
        XCTAssertFalse(FileManager.default.fileExists(atPath: root.appendingPathComponent("helper/setup.json").path))
        XCTAssertFalse(FileManager.default.fileExists(atPath: root.appendingPathComponent("helper/cogletd.pid").path))
        XCTAssertFalse(FileManager.default.fileExists(atPath: root.appendingPathComponent("state.wal").path))
    }
}
