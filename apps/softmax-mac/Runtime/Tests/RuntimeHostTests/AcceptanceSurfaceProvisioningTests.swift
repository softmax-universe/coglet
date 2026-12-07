import Foundation
import XCTest
import CogletSurface
import SoftmaxAppSurface
@testable import SoftmaxRuntime

final class AcceptanceSurfaceProvisioningTests: XCTestCase {
    private let own = "coglet:" + String(repeating: "a", count: 64)
    private let source = "surface:" + String(repeating: "b", count: 64)
    private var repository: URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
    }
    private func bytes(_ value: [String: Any]) throws -> Data { try JSONSerialization.data(withJSONObject: value) }
    private func config() throws -> [String: Any] {
        let names = AcceptanceSurfaceProvisioning.actions.sorted()
        let plan: [String: Any] = ["profile": AcceptanceSurfaceProvisioning.profile, "coglet": own, "surface": source,
            "operations": names, "commands": ["acceptance clear": ["capability": "overlay.clear", "args": ["id": "all"]]]]
        let pins = [("screen", AppSurfaceProvisioning.screenCatalogPin), ("overlay", AppSurfaceProvisioning.overlayCatalogPin),
                    ("browser", BrowserSurfaceProvisioning.catalogPin), ("mcp", AppSurfaceProvisioning.mcpCatalogPin),
                    ("macos", AppSurfaceProvisioning.macOSCatalogPin)]
        let catalogs = try pins.map { name, pin in
            ["json": try String(contentsOf: repository.appendingPathComponent("apps/softmax-mac/Resources/Catalogs/\(name).catalog.v1.json"), encoding: .utf8), "sha256": pin]
        }
        return ["setup": ["contract_profile": "surface-0.2", "manifest": ["version": "1.0", "id": own,
            "subscriptions": ["speech.start", "speech.end", "action.outcome"], "required_capabilities": names,
            "exclusive_outputs": ["audio.mic", "audio.speaker", "overlay.surface", "macos.gui"]],
            "initial_files": [AcceptanceSurfaceProvisioning.path: try bytes(plan).map { String(format: "%02x", $0) }.joined()]],
            "trusted_extension_catalogs": catalogs]
    }
    func testAllFamiliesComposeOnlyForExplicitAttendedSelectionAndMCPStaysIndependent() throws {
        let p = try RuntimeSurfaceProvision(configuration: bytes(config()))
        XCTAssertTrue(p.enablesScreen); XCTAssertTrue(p.enablesOverlay); XCTAssertTrue(p.enablesBrowser); XCTAssertTrue(p.enablesMacOS)
        XCTAssertFalse(p.enablesApp); XCTAssertNil(p.faceWork); XCTAssertNil(p.browserWork)
        XCTAssertTrue(p.operationNames.contains("overlay.sketch")); XCTAssertTrue(p.operationNames.contains("overlay.figure"))
        XCTAssertTrue(p.operationNames.contains("macos.step")); XCTAssertTrue(p.operationNames.contains("browser.commit"))
        XCTAssertFalse(p.operationNames.contains("mcp.call")); XCTAssertFalse(p.operationNames.contains("mcp.write_call"))
        XCTAssertEqual(p.resources, ["audio.mic", "audio.speaker", "overlay.surface", "macos.gui"])
        XCTAssertNoThrow(try p.validateBinding(surface: source, coglet: own))
        XCTAssertThrowsError(try p.validateBinding(surface: "surface:" + String(repeating: "c", count: 64), coglet: own))
    }
    func testMarkerIsNotAnImplicitProductionCatalogWidening() throws {
        var c = try config(); var setup = c["setup"] as! [String: Any]
        setup["initial_files"] = [:]; c["setup"] = setup
        XCTAssertThrowsError(try RuntimeSurfaceProvision(configuration: bytes(c)))
        XCTAssertThrowsError(try AppSurfaceProvisioning(configuration: bytes(config())))
    }
    func testMissingDuplicateOrTamperedPinFailsClosed() throws {
        for variant in 0..<3 {
            var c = try config(); var catalogs = c["trusted_extension_catalogs"] as! [[String: String]]
            if variant == 0 { catalogs.removeLast() }
            if variant == 1 { catalogs[4] = catalogs[0] }
            if variant == 2 { catalogs[0]["json"]! += " " }
            c["trusted_extension_catalogs"] = catalogs
            XCTAssertThrowsError(try RuntimeSurfaceProvision(configuration: bytes(c)))
        }
    }
    func testManifestCannotAddOperationsResourcesOrWorkBindings() throws {
        for variant in 0..<4 {
            var c = try config(); var setup = c["setup"] as! [String: Any]
            var m = setup["manifest"] as! [String: Any]
            if variant == 0 { m["required_capabilities"] = ["browser.eval"] }
            if variant == 1 { m["exclusive_outputs"] = ["audio.mic", "audio.speaker"] }
            if variant == 2 { setup["contract_profile"] = "surface-0.1" }
            if variant == 3 {
                var files = setup["initial_files"] as! [String: Any]; files["/code/face/work.json"] = "7b7d"; setup["initial_files"] = files
            }
            setup["manifest"] = m; c["setup"] = setup
            XCTAssertThrowsError(try RuntimeSurfaceProvision(configuration: bytes(c)))
        }
    }
}
