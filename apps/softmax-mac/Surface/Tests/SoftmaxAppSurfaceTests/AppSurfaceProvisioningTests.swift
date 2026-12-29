import Foundation
import XCTest
@testable import SoftmaxAppSurface

final class AppSurfaceProvisioningTests: XCTestCase {
    private func config(profile: Any? = nil, catalog: Bool = false, names: [String] = [], resources: [String] = [], pin: String? = nil) throws -> Data {
        var setup: [String: Any] = ["manifest": ["subscriptions": names, "required_capabilities": names, "exclusive_outputs": resources]]
        if let profile { setup["contract_profile"] = profile }
        var root: [String: Any] = ["setup": setup]
        if catalog {
            let base = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            root["trusted_extension_catalog"] = ["json": try String(contentsOf: base.appendingPathComponent("catalog.v1.json"), encoding: .utf8),
                "sha256": pin ?? AppSurfaceProvisioning.catalogPin]
        }
        return try JSONSerialization.data(withJSONObject: root)
    }
    func testDefaultRetainsSpeechAndDoesNotInferCatalogOrAuthority() throws {
        let p = try AppSurfaceProvisioning(configuration: config(names: ["speech.speak_chunk"]))
        XCTAssertEqual(p.profile.rawValue, "surface-0.1")
        XCTAssertNil(p.catalog)
        XCTAssertFalse(p.enablesApp)
        XCTAssertEqual(p.operationNames, ["speech.start", "speech.end", "speech.speak_chunk"])
        XCTAssertFalse(p.resources.contains("softmax.app_control"))
        for selector: Any in ["", "surface-0.3", "0.2", 2, NSNull()] {
            XCTAssertThrowsError(try AppSurfaceProvisioning(configuration: config(profile: selector)))
        }
        XCTAssertThrowsError(try AppSurfaceProvisioning(configuration: config(profile: "surface-0.2", names: ["softmax.app.state"])))
        XCTAssertThrowsError(try AppSurfaceProvisioning(configuration: config(catalog: true, names: ["softmax.app.state"])))
    }
    func testFoundationSelectsEveryViewAndFocusOperationWithoutBroadeningCatalog() throws {
        let names = ["softmax.app.state", "softmax.app.controls", "softmax.app.view_changed",
            "softmax.app.focus_changed", "softmax.app.window_changed", "softmax.app.navigate",
            "softmax.app.open_window", "softmax.app.close_window", "softmax.app.set_focus"]
        let p = try AppSurfaceProvisioning(configuration: config(profile: "surface-0.2", catalog: true,
            names: names, resources: ["softmax.app_control"]))
        XCTAssertEqual(p.operationNames, Set(names + ["speech.start", "speech.end"]))
        XCTAssertEqual(Set(p.operations.map(\.name)), p.operationNames)
        // Keep exact catalog/persistence identity: the subset is admission, not
        // a rewritten catalog that would reinterpret an existing ledger.
        XCTAssertEqual(p.catalog?.operations.count, 13)
        XCTAssertFalse(p.resources.contains("softmax.app_sensitive_control"))
    }

    func testOrdinaryControlsSelectInvokeAndValueChangesWithoutSensitiveAuthority() throws {
        let names = ["softmax.app.invoke", "softmax.app.control_changed"]
        for resources in [[], ["softmax.app_control"]] {
            let p = try AppSurfaceProvisioning(configuration: config(profile: "surface-0.2", catalog: true,
                names: names, resources: resources))
            XCTAssertEqual(p.operationNames, Set(names + ["speech.start", "speech.end"]))
            XCTAssertEqual(p.catalog?.operations.count, 13)
            XCTAssertEqual(p.resources.contains("softmax.app_control"), !resources.isEmpty)
            XCTAssertFalse(p.resources.contains("softmax.app_sensitive_control"))
        }
    }

    func testUnknownOperationsStillRefusedEvenWithBothResources() throws {
        for name in ["softmax.app.unknown", "softmax.app_sensitive", "softmax.app_sensitive.invoke"] {
            for resources in [[], ["softmax.app_control", "softmax.app_sensitive_control"]] {
                XCTAssertThrowsError(try AppSurfaceProvisioning(configuration: config(
                    profile: "surface-0.2", catalog: true,
                    names: ["softmax.app.state", name], resources: resources))) { error in
                    XCTAssertEqual(error as? AppSurfaceFailure, .unsupported, name)
                }
            }
        }
    }

    func testReviewedCatalogIsPinnedAndManifestSelectionNeverGrantsSensitiveResource() throws {
        let p = try AppSurfaceProvisioning(configuration: config(profile: "surface-0.2", catalog: true,
            names: ["softmax.app.state", "softmax.app.set_focus"], resources: ["softmax.app_control"]))
        XCTAssertTrue(p.enablesApp)
        XCTAssertEqual(Set(p.operations.map(\.name)), ["speech.start", "speech.end", "softmax.app.state", "softmax.app.set_focus"])
        XCTAssertFalse(p.resources.contains("softmax.app_sensitive_control"))
        XCTAssertTrue(p.resources.contains("softmax.app_control"))
        let base = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        XCTAssertEqual(try String(contentsOf: base.appendingPathComponent("catalog.v1.sha256"), encoding: .utf8).trimmingCharacters(in: .whitespacesAndNewlines), AppSurfaceProvisioning.catalogPin)
        XCTAssertThrowsError(try AppSurfaceProvisioning(configuration: config(profile: "surface-0.2", catalog: true, pin: String(repeating: "0", count: 64))))
        XCTAssertThrowsError(try AppSurfaceProvisioning(configuration: config(profile: "surface-0.2", catalog: true, names: ["softmax.app.unknown"])))
    }

    func testMultiCatalogCompositionCoversScreenAndOverlayWithoutInferringGrantsOrResources() throws {
        let surfaceDir = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        let catalogsDir = surfaceDir.deletingLastPathComponent().appendingPathComponent("../../spec/catalogs")
        let screenJSON = try String(contentsOf: catalogsDir.appendingPathComponent("screen.catalog.v1.json"), encoding: .utf8)
        let overlayJSON = try String(contentsOf: catalogsDir.appendingPathComponent("overlay.catalog.v1.json"), encoding: .utf8)
        let appJSON = try String(contentsOf: surfaceDir.appendingPathComponent("catalog.v1.json"), encoding: .utf8)

        let catalogs: [[String: Any]] = [
            ["json": appJSON, "sha256": AppSurfaceProvisioning.catalogPin],
            ["json": screenJSON, "sha256": AppSurfaceProvisioning.screenCatalogPin],
            ["json": overlayJSON, "sha256": AppSurfaceProvisioning.overlayCatalogPin],
        ]
        let manifest: [String: Any] = [
            "subscriptions": ["screen.frame_ready", "screen.revoked", "overlay.action", "overlay.dismissed"],
            "required_capabilities": ["softmax.app.state", "screen.active_window", "screen.capture", "overlay.state", "overlay.point"],
            "exclusive_outputs": ["softmax.app_control"], // intentionally omit overlay.surface
        ]
        let root: [String: Any] = [
            "setup": ["contract_profile": "surface-0.2", "manifest": manifest],
            "trusted_extension_catalogs": catalogs,
        ]
        let provision = try AppSurfaceProvisioning(configuration: try JSONSerialization.data(withJSONObject: root))
        XCTAssertTrue(provision.enablesApp)
        XCTAssertTrue(provision.enablesScreen)
        XCTAssertTrue(provision.enablesOverlay)
        XCTAssertTrue(provision.operationNames.contains("screen.capture"))
        XCTAssertTrue(provision.operationNames.contains("overlay.point"))
        XCTAssertFalse(provision.resources.contains("overlay.surface"), "overlay.surface must never be inferred")

        // Mixing both singular and plural keys fails closed.
        var duplicate = root
        duplicate["trusted_extension_catalog"] = catalogs[0]
        XCTAssertThrowsError(try AppSurfaceProvisioning(configuration: try JSONSerialization.data(withJSONObject: duplicate)))
    }
    func testInteractionCatalogIsOptInAndPinned() throws {
        let surfaceDir = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        let path = surfaceDir.deletingLastPathComponent().appendingPathComponent("../../spec/catalogs/interaction_session.catalog.v1.json")
        let json = try String(contentsOf: path, encoding: .utf8)
        let manifest: [String: Any] = ["subscriptions": ["interaction.session_closed"],
            "required_capabilities": ["interaction.inject_context"], "exclusive_outputs": []]
        var root: [String: Any] = ["setup": ["manifest": manifest]]
        XCTAssertThrowsError(try AppSurfaceProvisioning(configuration: JSONSerialization.data(withJSONObject: root)))
        root["trusted_extension_catalog"] = ["json": json, "sha256": AppSurfaceProvisioning.interactionSessionCatalogPin]
        let provision = try AppSurfaceProvisioning(configuration: JSONSerialization.data(withJSONObject: root))
        XCTAssertTrue(provision.operationNames.contains("interaction.inject_context"))
        XCTAssertTrue(provision.operationNames.contains("interaction.session_closed"))
        root["trusted_extension_catalog"] = ["json": json + " ", "sha256": AppSurfaceProvisioning.interactionSessionCatalogPin]
        XCTAssertThrowsError(try AppSurfaceProvisioning(configuration: JSONSerialization.data(withJSONObject: root)))
    }

}
