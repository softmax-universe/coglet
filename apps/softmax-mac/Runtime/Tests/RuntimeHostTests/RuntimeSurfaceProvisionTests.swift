import Foundation
import XCTest
import CogletSurface
import SoftmaxAppSurface
@testable import SoftmaxRuntime

/// Merge regression: runtime selection must preserve main's explicit composition
/// without admitting that composition into the narrower S4a browser path.
final class RuntimeSurfaceProvisionTests: XCTestCase {
    private var repository: URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
    }
    private func record(_ name: String, pin: String) throws -> [String: String] {
        let path: String
        switch name {
        case "intent": path = "spec/catalogs/intent.catalog.v1.json"
        case "softmax.app": path = "apps/softmax-mac/Surface/catalog.v1.json"
        default: path = "apps/softmax-mac/Resources/Catalogs/\(name).catalog.v1.json"
        }
        return ["json": try String(contentsOf: repository.appendingPathComponent(path), encoding: .utf8), "sha256": pin]
    }
    private func configuration(required: [String], subscriptions: [String] = [], resources: [String] = []) -> [String: Any] {
        ["setup": ["contract_profile": "surface-0.2", "manifest": [
            "id": "coglet:" + String(repeating: "a", count: 64),
            "subscriptions": subscriptions, "required_capabilities": required, "exclusive_outputs": resources]]]
    }
    private func bytes(_ config: [String: Any]) throws -> Data {
        try JSONSerialization.data(withJSONObject: config)
    }
    private func workConfiguration() throws -> [String: Any] {
        var config = configuration(required: ["intent.request", "intent.cancel", "speech.work_result", "speech.work_state"],
            subscriptions: ["intent.report", "speech.work_intent", "speech.work_done"])
        let work: [String: Any] = ["catalog_sha256": FaceWorkProvisioning.catalogPin,
            "speech_source": "surface:" + String(repeating: "b", count: 64),
            "router_source": "surface:" + String(repeating: "c", count: 64),
            "executor": "coglet:" + String(repeating: "d", count: 64), "timeout_us": 1_000_000]
        var setup = try XCTUnwrap(config["setup"] as? [String: Any])
        setup["initial_files"] = [FaceWorkProvisioning.path: try bytes(work).map { String(format: "%02x", $0) }.joined()]
        config["setup"] = setup
        config["trusted_extension_catalog"] = try record("intent", pin: FaceWorkProvisioning.catalogPin)
        return config
    }

    func testNonBrowserCompositionPreservesSelectionsAndExplicitResources() throws {
        var config = configuration(required: ["softmax.app.state", "screen.capture", "overlay.card"], resources: ["overlay.surface"])
        config["trusted_extension_catalogs"] = try [record("softmax.app", pin: AppSurfaceProvisioning.catalogPin),
            record("screen", pin: AppSurfaceProvisioning.screenCatalogPin), record("overlay", pin: AppSurfaceProvisioning.overlayCatalogPin)]
        let data = try bytes(config)
        let expected = try AppSurfaceProvisioning(configuration: data)
        let provision = try RuntimeSurfaceProvision(configuration: data)
        XCTAssertTrue(provision.enablesApp); XCTAssertTrue(provision.enablesScreen); XCTAssertTrue(provision.enablesOverlay)
        XCTAssertFalse(provision.enablesBrowser); XCTAssertNil(provision.faceWork)
        XCTAssertEqual(provision.operationNames, expected.operationNames)
        XCTAssertEqual(Set(provision.operations.map(\.name)), Set(expected.operations.map(\.name)))
        XCTAssertEqual(provision.resources, expected.resources)
        XCTAssertFalse(provision.resources.contains("screen.capture"))
        XCTAssertFalse(provision.operationNames.contains("overlay.figure"))
    }

    func testMCPManifestAdmissionDoesNotAddOrdinaryGrants() throws {
        var config = configuration(required: ["speech.speak_chunk", "mcp.accounts", "mcp.call", "mcp.write_call"],
                                   subscriptions: ["mcp.catalog_changed"])
        XCTAssertThrowsError(try RuntimeSurfaceProvision(configuration: bytes(config)))
        let mcp = try record("mcp", pin: AppSurfaceProvisioning.mcpCatalogPin)
        config["trusted_extension_catalogs"] = [try record("softmax.app", pin: AppSurfaceProvisioning.catalogPin), mcp]
        let provision = try RuntimeSurfaceProvision(configuration: bytes(config))
        XCTAssertNotNil(provision.catalog?.operations.first { $0.name == "mcp.write_call" })
        XCTAssertEqual(provision.operationNames, ["speech.start", "speech.end", "speech.speak_chunk"])
        XCTAssertFalse(provision.operations.contains { $0.name.hasPrefix("mcp.") })
        XCTAssertEqual(provision.resources, ["audio.mic", "audio.speaker"])
        config["trusted_extension_catalogs"] = [["json": mcp["json"]! + " ", "sha256": AppSurfaceProvisioning.mcpCatalogPin]]
        XCTAssertThrowsError(try RuntimeSurfaceProvision(configuration: bytes(config)))
    }

    func testFaceWorkIsForwardedAndRequiresItsPinnedCatalog() throws {
        var config = try workConfiguration()
        let data = try bytes(config)
        let provision = try RuntimeSurfaceProvision(configuration: data)
        XCTAssertEqual(provision.faceWork, try AppSurfaceProvisioning(configuration: data).faceWork)
        XCTAssertNotNil(provision.faceWork)
        XCTAssertTrue(provision.operationNames.contains("intent.request"))
        XCTAssertFalse(provision.enablesBrowser)
        config.removeValue(forKey: "trusted_extension_catalog")
        XCTAssertThrowsError(try RuntimeSurfaceProvision(configuration: bytes(config)))
    }

    func testBrowserStaysSingleCatalogWithoutScreenOverlayOrWork() throws {
        var config = configuration(required: ["browser.tabs"])
        config["trusted_extension_catalog"] = try record("browser", pin: BrowserSurfaceProvisioning.catalogPin)
        let provision = try RuntimeSurfaceProvision(configuration: bytes(config))
        XCTAssertTrue(provision.enablesBrowser)
        XCTAssertFalse(provision.enablesApp); XCTAssertFalse(provision.enablesScreen); XCTAssertFalse(provision.enablesOverlay)
        XCTAssertNil(provision.faceWork)
        XCTAssertFalse(provision.operationNames.contains("browser.commit"))
        config["trusted_extension_catalogs"] = try [record("screen", pin: AppSurfaceProvisioning.screenCatalogPin)]
        XCTAssertThrowsError(try RuntimeSurfaceProvision(configuration: bytes(config)))
    }

    func testBrowserCatalogCannotSilentlyIgnoreFaceWorkSetup() throws {
        var config = try workConfiguration()
        // Remove work operation requests so BrowserSurfaceProvisioning alone
        // would accept the manifest and silently ignore the installed work slot.
        var setup = try XCTUnwrap(config["setup"] as? [String: Any])
        setup["manifest"] = try XCTUnwrap(configuration(required: ["browser.tabs"])["setup"] as? [String: Any])["manifest"]
        config["setup"] = setup
        config["trusted_extension_catalog"] = try record("browser", pin: BrowserSurfaceProvisioning.catalogPin)
        XCTAssertNoThrow(try BrowserSurfaceProvisioning(configuration: bytes(config)))
        XCTAssertThrowsError(try RuntimeSurfaceProvision(configuration: bytes(config)))
    }

    func testBrowserArrayAndMixedCatalogCompositionAreRefused() throws {
        var config = configuration(required: ["browser.tabs"])
        config["trusted_extension_catalogs"] = try [record("browser", pin: BrowserSurfaceProvisioning.catalogPin)]
        XCTAssertThrowsError(try RuntimeSurfaceProvision(configuration: bytes(config)))
        config["trusted_extension_catalogs"] = try [record("browser", pin: BrowserSurfaceProvisioning.catalogPin),
            record("screen", pin: AppSurfaceProvisioning.screenCatalogPin)]
        XCTAssertThrowsError(try RuntimeSurfaceProvision(configuration: bytes(config)))
    }
}