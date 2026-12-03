import XCTest
import CogletSurface
@testable import SoftmaxAppSurface

final class FaceWorkProvisioningTests: XCTestCase {
    private let speech = "surface:" + String(repeating: "a", count: 64)
    private let router = "surface:" + String(repeating: "b", count: 64)
    private var config: [String: Any] {
        ["catalog_sha256": FaceWorkProvisioning.catalogPin, "speech_source": speech,
         "router_source": router, "executor": "coglet:" + String(repeating: "c", count: 64), "timeout_us": 1_000_000]
    }
    private func data(_ value: [String: Any]) throws -> Data { try JSONSerialization.data(withJSONObject: value) }
    private func setup(_ value: [String: Any]) throws -> [String: Any] {
        ["initial_files": [FaceWorkProvisioning.path: try data(value).map { String(format: "%02x", $0) }.joined()],
         "manifest": ["id": "coglet:" + String(repeating: "d", count: 64),
                      "subscriptions": ["intent.report", "speech.work_intent", "speech.work_done"],
                      "required_capabilities": ["intent.request", "intent.cancel", "speech.work_result", "speech.work_state"]]]
    }
    func testAbsentConfigurationDoesNotInferWork() throws {
        XCTAssertNil(try FaceWorkProvisioning.load(setup: [:]))
    }
    func testExactConfigurationAndExplicitSelections() throws {
        let parsed = try XCTUnwrap(FaceWorkProvisioning.load(setup: setup(config)))
        XCTAssertEqual(parsed.speechSource, speech)
        XCTAssertEqual(parsed.routerSource, router)
        XCTAssertEqual(parsed.timeoutUS, 1_000_000)
        var value = try setup(config)
        value["manifest"] = ["subscriptions": ["intent.report"], "required_capabilities": ["intent.request"]]
        XCTAssertThrowsError(try FaceWorkProvisioning.load(setup: value))
    }
    func testUnknownFieldsWrongPinSameSourceAndMalformedIdentitiesFailClosed() throws {
        for (key, invalid) in [("extra", "not authority"), ("catalog_sha256", String(repeating: "0", count: 64)),
                               ("router_source", speech), ("speech_source", "surface:bad"),
                               ("executor", "hub:" + String(repeating: "c", count: 64))] {
            var value = config; value[key] = invalid
            XCTAssertThrowsError(try FaceWorkProvisioning(json: data(value)), key)
        }
        for timeout in [0, -1, 30_000_001, true, 1.5, "1000"] as [Any] {
            var value = config; value["timeout_us"] = timeout
            XCTAssertThrowsError(try FaceWorkProvisioning(json: data(value)))
        }
        XCTAssertThrowsError(try FaceWorkProvisioning.load(setup: ["initial_files": [FaceWorkProvisioning.path: "0g"]]))
    }
    func testInstalledExecutorMustDifferFromExactFaceActor() throws {
        var value = config
        value["executor"] = "coglet:" + String(repeating: "d", count: 64)
        XCTAssertThrowsError(try FaceWorkProvisioning.load(setup: setup(value)))
        for invalid in ["coglet:bad", "surface:" + String(repeating: "d", count: 64), NSNull()] as [Any] {
            var installed = try setup(config)
            var manifest = installed["manifest"] as! [String: Any]
            manifest["id"] = invalid
            installed["manifest"] = manifest
            XCTAssertThrowsError(try FaceWorkProvisioning.load(setup: installed))
        }
    }
    func testLegacyOutcomeSubscriptionDoesNotBecomeAnAdapterCapability() throws {
        let root: [String: Any] = ["setup": ["manifest": [
            "subscriptions": ["speech.start", "speech.end", "action.outcome"],
            "required_capabilities": ["speech.speak_chunk"], "exclusive_outputs": [String]()]]]
        let provision = try AppSurfaceProvisioning(configuration: data(root))
        XCTAssertNil(provision.faceWork)
        XCTAssertEqual(provision.operationNames, ["speech.start", "speech.end", "speech.speak_chunk"])
        XCTAssertFalse(provision.enablesApp)
        XCTAssertEqual(provision.resources, ["audio.mic", "audio.speaker"])
    }
    func testCatalogIsReleasePinnedAndAddsOnlyExplicitFaceOperations() throws {
        let repository = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent()
        let catalog = try Data(contentsOf: repository.appendingPathComponent("spec/catalogs/intent.catalog.v1.json"))
        let pin = try String(contentsOf: repository.appendingPathComponent("spec/catalogs/intent.catalog.v1.sha256"), encoding: .utf8)
            .trimmingCharacters(in: .whitespacesAndNewlines)
        XCTAssertEqual(pin, FaceWorkProvisioning.catalogPin, "Update the Swift release pin with the spec artifact")
        let root: [String: Any] = ["setup": try setup(config),
            "trusted_extension_catalog": ["json": String(decoding: catalog, as: UTF8.self), "sha256": pin]]
        var installed = root
        var configured = try setup(config)
        var manifest = configured["manifest"] as! [String: Any]
        manifest["exclusive_outputs"] = [String]()
        configured["manifest"] = manifest; installed["setup"] = configured
        let provision = try AppSurfaceProvisioning(configuration: data(installed))
        XCTAssertTrue(provision.operationNames.contains("intent.request"))
        XCTAssertFalse(provision.operationNames.contains("intent.assign"))
        XCTAssertFalse(provision.operationNames.contains("intent.complete"))
        XCTAssertFalse(provision.operationNames.contains("memory.write"))
        XCTAssertFalse(provision.resources.contains("display.overlay"))
    }
}
