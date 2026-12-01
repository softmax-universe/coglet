import Foundation
import XCTest
@testable import SoftmaxAppSurface

final class SettingsSafetyProvisioningTests: XCTestCase {
    private func provision(_ names: [String], resources: [String] = []) throws -> AppSurfaceProvisioning {
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        let catalog = try String(contentsOf: root.appendingPathComponent("catalog.v1.json"), encoding: .utf8)
        return try AppSurfaceProvisioning(configuration: JSONSerialization.data(withJSONObject: [
            "setup": ["contract_profile": "surface-0.2", "manifest": ["subscriptions": [],
                "required_capabilities": names, "exclusive_outputs": resources]],
            "trusted_extension_catalog": ["json": catalog, "sha256": AppSurfaceProvisioning.catalogPin]
        ]))
    }
    func testSettingsAndSensitiveSelectionNeverInfersResourceOrOtherOperations() throws {
        for name in ["softmax.app.set_setting", "softmax.app.invoke_sensitive"] {
            for resources in [[], ["softmax.app_control"], ["softmax.app_sensitive_control"]] {
                let p = try provision([name], resources: resources)
                XCTAssertEqual(p.operationNames, ["speech.start", "speech.end", name])
                XCTAssertEqual(p.resources.intersection(["softmax.app_control", "softmax.app_sensitive_control"]), Set(resources))
                XCTAssertEqual(p.catalog?.operations.count, 13)
                let operation = try XCTUnwrap(p.operations.first { $0.name == name })
                XCTAssertEqual(operation.entry, name == "softmax.app.invoke_sensitive" ? "softmax.app_sensitive" : "softmax.app")
                XCTAssertEqual(operation.resources, [name == "softmax.app.invoke_sensitive" ? "softmax.app_sensitive_control" : "softmax.app_control"])
            }
        }
    }
}
