import Foundation
import XCTest
import CogletSurface
import CogletTypes
@testable import SoftmaxAppSurface

private typealias V = CogletTypes.CBORValue
private final class LegacyBackend: SurfaceNativeBackend {
    var begins = 0
    func preflight(action: V, now: UInt64) throws {}
    func begin(action: V, epoch: UInt64, now: UInt64) throws -> NativeSurfaceResult? {
        begins += 1
        return .succeeded(.map([]))
    }
    func read(operation: String, args: V, owner: String, now: UInt64) throws -> V { throw NativeSurfaceError("unavailable") }
    func stop(owner: String?) {}
}

final class LegacyOverlayProvisioningTests: XCTestCase {
    private var surface: URL {
        URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
    }
    private func catalog(legacy: Bool) throws -> String {
        let path = legacy ? surface.appendingPathComponent("Tests/SoftmaxAppSurfaceTests/Fixtures/overlay.rc9.catalog.v1.json")
            : surface.deletingLastPathComponent().appendingPathComponent("Resources/Catalogs/overlay.catalog.v1.json")
        return try String(contentsOf: path, encoding: .utf8)
    }
    private func record(legacy: Bool) throws -> [String: String] {
        ["json": try catalog(legacy: legacy), "sha256": legacy ? AppSurfaceProvisioning.legacyOverlayCatalogPin : AppSurfaceProvisioning.overlayCatalogPin]
    }
    private func config(_ records: [[String: String]], names: [String], resources: [String] = []) throws -> Data {
        try JSONSerialization.data(withJSONObject: ["setup": ["contract_profile": "surface-0.2", "manifest": [
            "subscriptions": [], "required_capabilities": names, "exclusive_outputs": resources]], "trusted_extension_catalogs": records])
    }
    private func provision(legacy: Bool, names: [String], resources: [String] = []) throws -> AppSurfaceProvisioning {
        try AppSurfaceProvisioning(configuration: config([record(legacy: legacy)], names: names, resources: resources))
    }

    func testExactRC9AndCurrentCatalogsSelectOnlyQualifiedOperations() throws {
        let names = ["overlay.state", "overlay.point", "overlay.highlight", "overlay.card", "overlay.sketch",
                     "overlay.pause", "overlay.resume", "overlay.clear", "overlay.action", "overlay.dismissed"]
        for legacy in [true, false] {
            let p = try provision(legacy: legacy, names: names)
            XCTAssertEqual(p.operationNames, Set(names + ["speech.start", "speech.end"]))
            XCTAssertEqual(p.catalog?.pin, legacy ? AppSurfaceProvisioning.legacyOverlayCatalogPin : AppSurfaceProvisioning.overlayCatalogPin)
            XCTAssertFalse(p.resources.contains("overlay.surface"))
        }
        for name in ["overlay.figure", "overlay.edit"] {
            XCTAssertThrowsError(try provision(legacy: true, names: [name])) { error in
                XCTAssertEqual(error as? AppSurfaceFailure, .unsupported)
            }
            XCTAssertTrue(try provision(legacy: false, names: [name]).operationNames.contains(name))
        }
    }

    // Every admitted operation's full transitive schema graph must be equal,
    // not just its operation name or top-level schema URI.
    func testQualifiedNativeSchemasAreSemanticallyIdentical() throws {
        let old = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(catalog(legacy: true).utf8)) as? [String: Any])
        let new = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(catalog(legacy: false).utf8)) as? [String: Any])
        let oldRules = try XCTUnwrap(old["rules"] as? [String: Any])
        for key in ["schemas", "entries"] {
            XCTAssertTrue(NSDictionary(dictionary: try XCTUnwrap(old[key] as? [String: Any]))
                .isEqual(to: try XCTUnwrap(new[key] as? [String: Any])), key)
        }
        let newRules = try XCTUnwrap(new["rules"] as? [String: Any])
        let schemas = try XCTUnwrap(old["schemas"] as? [String: String])
        let operations = try XCTUnwrap(old["operations"] as? [String: [String: Any]])
        let currentOperations = try XCTUnwrap(new["operations"] as? [String: [String: Any]])
        var visited = Set<String>()
        func visit(_ node: Any) throws {
            if let object = node as? [String: Any] {
                if object["op"] as? String == "ref", let name = object["name"] as? String, visited.insert(name).inserted {
                    let before = try XCTUnwrap(oldRules[name]), after = try XCTUnwrap(newRules[name])
                    XCTAssertTrue(NSDictionary(dictionary: ["rule": before]).isEqual(to: ["rule": after]), name)
                    try visit(before)
                }
                for value in object.values { try visit(value) }
            } else if let array = node as? [Any] { for value in array { try visit(value) } }
        }
        for (name, op) in operations where !["overlay.figure", "overlay.edit"].contains(name) {
            XCTAssertTrue(NSDictionary(dictionary: op).isEqual(to: try XCTUnwrap(currentOperations[name])), name)
            for field in ["input", "output"] {
                if let uri = op[field] as? String {
                    try visit(["op": "ref", "name": try XCTUnwrap(schemas[uri])])
                }
            }
        }
        XCTAssertGreaterThan(visited.count, 10)
        XCTAssertFalse(visited.contains("overlay-figure-part"))
        XCTAssertFalse(NSDictionary(dictionary: try XCTUnwrap(oldRules["overlay-figure-part"] as? [String: Any]))
            .isEqual(to: try XCTUnwrap(newRules["overlay-figure-part"] as? [String: Any])))
    }

    func testTamperMismatchedPinsAndMixedVersionsFailClosed() throws {
        let old = try record(legacy: true), new = try record(legacy: false)
        for records in [[old, new], [old, old], [["json": old["json"]! + " ", "sha256": old["sha256"]!]],
                        [["json": new["json"]!, "sha256": old["sha256"]!]], [["json": old["json"]!, "sha256": new["sha256"]!]]] {
            XCTAssertThrowsError(try AppSurfaceProvisioning(configuration: config(records, names: ["overlay.clear"])))
        }
    }

    func testOriginalCatalogLedgerRecordsAndEpochsSurviveReopenWithoutIdentityRewrite() throws {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: dir) }
        let owner = "coglet:" + String(repeating: "b", count: 64)
        let identity = "surface:" + String(repeating: "a", count: 64)
        let cid = String(repeating: "1", count: 32)
        let p = try provision(legacy: true, names: ["overlay.clear"], resources: ["overlay.surface"])
        let backend = LegacyBackend()
        func open(_ p: AppSurfaceProvisioning, new: Bool = false) throws -> SurfaceSession {
            try SurfaceSession(identity: identity, boundCoglets: [owner], operations: p.operations,
                store: FileSurfaceLedger(directory: dir, newIdentity: new), backend: backend, contractProfile: p.profile,
                trustedCatalog: p.catalog, initialGrants: [.init(coglet: owner, operations: ["overlay.clear"], resources: ["overlay.surface"], expires: 100_000)],
                clock: { 10 }, correlation: { cid })
        }
        let session = try open(p, new: true)
        try session.start(); _ = session.drain()
        try session.receive(CogletTypes.CBORCodec.encodeProfile(.record([("type", .text("hello_reply")), ("body", .record([
            ("selection", .record([("version", .text("0.2"))])), ("correlation_id", .text(cid))]))])))
        _ = session.drain()
        try session.receive(CogletTypes.CBORCodec.encodeProfile(.record([("type", .text("act")), ("body", .record([
            ("grant_epoch", .unsigned(session.grantEpoch)), ("action", .record([
                ("id", .text(cid)), ("coglet", .text(owner)), ("capability", .text("overlay.clear")), ("args", .map([])),
                ("deadline", .unsigned(1000)), ("correlation_id", .text(cid))]))]))])))
        XCTAssertEqual(backend.begins, 1)
        try session.close()
        let before = try FileSurfaceLedger(directory: dir).load()
        let root = try CogletTypes.CBORCodec.decodeProfile(before)
        XCTAssertEqual(root["identity"], .text(identity))
        XCTAssertEqual(root["catalog_pin"], .text(AppSurfaceProvisioning.legacyOverlayCatalogPin))
        guard case .map(let rows) = root["records"] else { return XCTFail("missing records") }
        XCTAssertEqual(rows.count, 1)
        XCTAssertNotNil(rows.first?.value["outcome"])
        let reopened = try open(p)
        let opened = try CogletTypes.CBORCodec.decodeProfile(FileSurfaceLedger(directory: dir).load())
        for key in ["identity", "catalog_pin", "contract_profile", "records", "sequence"] { XCTAssertEqual(opened[key], root[key], key) }
        // A supported reopen advances epoch/work_epoch and marks running; it
        // must not reset the identity, sequence allocator or receipt history.
        XCTAssertGreaterThan(reopened.grantEpoch, session.grantEpoch)
        try reopened.start(); try reopened.close()
        let after = try CogletTypes.CBORCodec.decodeProfile(FileSurfaceLedger(directory: dir).load())
        for key in ["identity", "catalog_pin", "contract_profile", "records", "sequence"] { XCTAssertEqual(after[key], root[key], key) }
        XCTAssertGreaterThan(reopened.grantEpoch, session.grantEpoch)
        let retained = try FileSurfaceLedger(directory: dir).load()
        XCTAssertThrowsError(try open(provision(legacy: false, names: ["overlay.clear"])))
        XCTAssertEqual(try FileSurfaceLedger(directory: dir).load(), retained)
        XCTAssertEqual(backend.begins, 1)
    }
}
