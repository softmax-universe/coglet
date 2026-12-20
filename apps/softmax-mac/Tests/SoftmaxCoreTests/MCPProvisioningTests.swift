import XCTest
@testable import SoftmaxCore
import MCPHostCore
#if canImport(Darwin)
import Darwin
#else
import Glibc
#endif

final class MCPProvisioningTests: XCTestCase {
    private func temporary() throws -> URL {
        let url = FileManager.default.temporaryDirectory.appendingPathComponent("mcp-app-tests-" + UUID().uuidString)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        return url
    }
    private func selection() throws -> MCPReviewedSelection {
        let server = MCPBundledServer(id: "local", executableName: "ReviewedServer", executableSHA256: String(repeating: "a", count: 64))
        let schema = #"{"type":"object","additionalProperties":false}"#
        return .init(server: server, pins: [.init(server: "local", tool: "read", schemaJSON: schema,
            schemaSHA256: try MCPPolicy.schemaDigest(schema), effect: .read)])
    }
    func testOnlySignedInventoryCanAdmitServerAndReviewedSchemas() throws {
        var value = try selection()
        XCTAssertThrowsError(try value.validate(inventory: []))
        XCTAssertNoThrow(try value.validate(inventory: [value.server]))
        value.pins.append(value.pins[0])
        XCTAssertThrowsError(try value.validate(inventory: [value.server]))
    }
    func testChangedSchemaAndUnsafeExecutableNamesFailClosed() throws {
        var value = try selection()
        value.pins = [.init(server: "local", tool: "read", schemaJSON: "true", schemaSHA256: value.pins[0].schemaSHA256, effect: .read)]
        XCTAssertThrowsError(try value.validate(inventory: [value.server]))
        value = try selection()
        value.server = .init(id: "local", executableName: "../bin/sh", executableSHA256: String(repeating: "a", count: 64))
        XCTAssertThrowsError(try value.validate(inventory: [value.server]))
    }
    func testHostPayloadUsesInstalledIdentityFiniteReviewedOperationsAndRetainedHistory() throws {
        let value = try selection(), base = try temporary()
        defer { try? FileManager.default.removeItem(at: base) }
        XCTAssertEqual(chmod(base.path, 0o700), 0)
        let store = try MCPPrivateStore(directory: base)
        let owner = "coglet:" + String(repeating: "a", count: 64)
        let surface = "surface:" + String(repeating: "b", count: 64)
        for (name, object): (String, [String: Any]) in [
            ("mcp-binding.json", ["surface": surface, "permitted_coglets": [owner]]),
            ("binding.json", ["surface": "surface:" + String(repeating: "c", count: 64), "permitted_coglets": [owner]]),
            ("router_binding.json", ["surface": "surface:" + String(repeating: "d", count: 64), "permitted_coglets": [owner]]),
            ("runtime.json", ["setup": ["contract_profile": "surface-0.2", "manifest": ["id": owner]]])
        ] {
            try store.write(JSONSerialization.data(withJSONObject: object), name: name)
        }
        let history = try MCPPrivateStore(directory: base.appendingPathComponent("mcp-surface"))
        // Payload-only fixture; the separate MCPAdapterTests exercise SDK ledger decoding.
        try history.write(Data([0xa1, 0x61, 0x78, 0xf6]), name: "ledger.cbor")
        let installed = try MCPInstalledContext.load(runtimeDirectory: base)
        let empty = MCPAppHostConfiguration(unconfigured: installed, runtimeUID: 501, teamID: "ABCDEFGHIJ",
            runDirectory: base, approvalDeadlineNS: 123)
        let emptyJSON = try XCTUnwrap(JSONSerialization.jsonObject(with: JSONEncoder().encode(empty)) as? [String: Any])
        for key in ["pins", "localServers", "localSecretServers", "managedServers"] {
            XCTAssertEqual((emptyJSON[key] as? [Any])?.count, 0, key)
        }
        XCTAssertEqual((emptyJSON["grants"] as? [String: Any])?["operations"] as? [String], ["mcp.accounts", "mcp.catalog"])
        XCTAssertEqual(emptyJSON["approvalDeadlineNS"] as? UInt64, 123)
        XCTAssertEqual(emptyJSON["owner"] as? String, owner)
        XCTAssertEqual(emptyJSON["identity"] as? String, surface)
        XCTAssertEqual(emptyJSON["newIdentity"] as? Bool, false)
        let deployment = try MCPManagedProvisioningTests.deployment()
        let review = try MCPManagedReview(deployment: deployment, serverIDs: ["gmail"], allowWrites: false)
        let managed = MCPAppHostConfiguration(managed: review, installed: installed, runtimeUID: 501,
            teamID: "ABCDEFGHIJ", runDirectory: base, approvalDeadlineNS: 123)
        let managedData = try JSONEncoder().encode(managed)
        let payload = try JSONDecoder().decode(MCPManagedProvisioningTests.HostPayload.self, from: managedData)
        XCTAssertEqual(payload.managedServers, review.authorized.managedServers)
        XCTAssertEqual(payload.pins, review.authorized.pins)
        XCTAssertEqual(payload.approvalDeadlineNS, 123)
        XCTAssertFalse(payload.newIdentity)
        XCTAssertEqual(payload.identity, surface); XCTAssertEqual(payload.owner, owner)
        XCTAssertEqual(payload.ledgerDirectory, installed.ledgerDirectory.path)
        XCTAssertEqual(payload.grants.operations, review.operations.operations)
        XCTAssertEqual(payload.grants.expires, 300_000_000)
        XCTAssertTrue(payload.localServers.isEmpty); XCTAssertTrue(payload.localSecretServers.isEmpty)
        _ = try deployment.authorize(leaseEndpoint: payload.leaseEndpoint, keychainService: payload.keychainService,
            keychainAccount: payload.keychainAccount, managed: payload.managedServers, local: payload.localServers,
            secretLocalIDs: payload.localSecretServers, pins: payload.pins)
        XCTAssertFalse(String(decoding: managedData, as: UTF8.self).contains("api_key"))
        let operations = try MCPAppOperationSelection(allowWrites: false)
        let config = MCPAppHostConfiguration(selection: value, installed: installed, operations: operations,
            executable: base.appendingPathComponent("Server"), runtimeUID: 501, teamID: "ABCDEFGHIJ",
            runtimeSigningIdentifier: "cogletd", runDirectory: base)
        let object = try XCTUnwrap(JSONSerialization.jsonObject(with: JSONEncoder().encode(config)) as? [String: Any])
        XCTAssertTrue((object["managedServers"] as? [String])!.isEmpty)
        XCTAssertNil(object["leaseEndpoint"]); XCTAssertNil(object["keychainService"])
        let local = try XCTUnwrap((object["localServers"] as? [[String: Any]])?.first)
        XCTAssertTrue((local["environment"] as? [String: String])!.isEmpty)
        XCTAssertTrue((local["arguments"] as? [String])!.isEmpty)
        XCTAssertEqual(object["identity"] as? String, surface)
        XCTAssertEqual(object["owner"] as? String, owner)
        XCTAssertEqual(object["newIdentity"] as? Bool, false)
        XCTAssertEqual(object["ledgerDirectory"] as? String, history.directory.path)
        XCTAssertEqual((object["grants"] as? [String: Any])?["operations"] as? [String], operations.operations)
        XCTAssertEqual((object["grants"] as? [String: Any])?["expires"] as? UInt64, 300_000_000)
    }
    func testAtomicPrivateWriteReplacesSymlinkWithoutTouchingTarget() throws {
        let root = try temporary(); defer { try? FileManager.default.removeItem(at: root) }
        let store = try MCPPrivateStore(directory: root.appendingPathComponent("private"))
        let target = root.appendingPathComponent("target")
        try Data("untouched".utf8).write(to: target)
        let pins = store.directory.appendingPathComponent("mcp-pins.json")
        try FileManager.default.createSymbolicLink(at: pins, withDestinationURL: target)
        try store.write(Data("reviewed".utf8))
        XCTAssertEqual(try String(contentsOf: target, encoding: .utf8), "untouched")
        XCTAssertEqual(try String(contentsOf: pins, encoding: .utf8), "reviewed")
        var s = stat(); XCTAssertEqual(lstat(pins.path, &s), 0)
        XCTAssertEqual(s.st_mode & 0o777, 0o600); XCTAssertEqual(s.st_mode & S_IFMT, S_IFREG)
        XCTAssertThrowsError(try store.write(Data(), name: "../escape"))
    }
    func testPreAuthRunDirectoryCheckRefusesUnsafeParentWithoutChangingIt() throws {
        let base = try temporary(); defer { try? FileManager.default.removeItem(at: base) }
        let root = base.appendingPathComponent("Softmax")
        XCTAssertThrowsError(try MCPPrivateStore.runDirectory(in: root, createIfMissing: false))
        XCTAssertFalse(FileManager.default.fileExists(atPath: root.path))
        XCTAssertEqual(mkdir(root.path, 0o755), 0)
        XCTAssertEqual(chmod(root.path, 0o755), 0)
        XCTAssertThrowsError(try MCPPrivateStore.runDirectory(in: root, createIfMissing: false))
        var info = stat()
        XCTAssertEqual(lstat(root.path, &info), 0)
        XCTAssertEqual(info.st_mode & 0o7777, 0o755)
        XCTAssertEqual(chmod(root.path, 0o700), 0)
        let run = try MCPPrivateStore.runDirectory(in: root, createIfMissing: false)
        XCTAssertFalse(FileManager.default.fileExists(atPath: run.path))
        XCTAssertEqual(try MCPPrivateStore.runDirectory(in: root, createIfMissing: true), run)
        XCTAssertEqual(chmod(run.path, 0o755), 0)
        XCTAssertThrowsError(try MCPPrivateStore.runDirectory(in: root, createIfMissing: false))
        XCTAssertThrowsError(try MCPPrivateStore.runDirectory(in: root, createIfMissing: true))
    }

    func testUnsafeDirectoryAndSymlinkAreRefused() throws {
        let root = try temporary(); defer { try? FileManager.default.removeItem(at: root) }
        XCTAssertThrowsError(try MCPPrivateStore(directory: root))
        let safe = root.appendingPathComponent("safe")
        _ = try MCPPrivateStore(directory: safe)
        let link = root.appendingPathComponent("link")
        try FileManager.default.createSymbolicLink(at: link, withDestinationURL: safe)
        XCTAssertThrowsError(try MCPPrivateStore(directory: link))
    }
    #if os(macOS)
    func testUntrustedTestProcessCannotProvisionSignedAppAuthority() {
        XCTAssertThrowsError(try MCPSignedBundle.verify())
    }
    #endif
    @MainActor func testLaunchFailureAndUnexpectedExitRemovePublishedConfiguration() async throws {
        let root = try temporary(); defer { try? FileManager.default.removeItem(at: root) }
        let store = try MCPPrivateStore(directory: root.appendingPathComponent("private"))
        let failed = MCPHostLifecycle(store: store, verify: {}, launch: { _ in throw MCPProvisioningError.unavailable }, stop: {})
        XCTAssertThrowsError(try failed.enable(configuration: Data("config".utf8)))
        XCTAssertEqual(failed.state, .failed)
        XCTAssertFalse(FileManager.default.fileExists(atPath: store.directory.appendingPathComponent("mcp-pins.json").path))
        var stopped = 0
        let running = MCPHostLifecycle(store: store, verify: {}, launch: { _ in }, stop: { stopped += 1 })
        try running.enable(configuration: Data("config".utf8))
        XCTAssertEqual(stopped, 1)
        running.processExited()
        XCTAssertEqual(stopped, 2, "unexpected exit must release the parent's pipe and reap its retained child")
        XCTAssertEqual(running.state, .failed)
        XCTAssertFalse(FileManager.default.fileExists(atPath: store.directory.appendingPathComponent("mcp-pins.json").path))
    }
    @MainActor func testLifecycleDefaultOffRestartOrderingAndFailureRemovesAuthority() async throws {
        let root = try temporary(); defer { try? FileManager.default.removeItem(at: root) }
        let store = try MCPPrivateStore(directory: root.appendingPathComponent("private"))
        var events: [String] = [], fail = false
        let owner = MCPHostLifecycle(store: store, verify: {
            events.append("verify"); if fail { throw MCPProvisioningError.unavailable }
        }, launch: { _ in events.append("launch") }, stop: { events.append("stop") })
        XCTAssertEqual(owner.state, .off); XCTAssertTrue(events.isEmpty)
        try owner.enable(configuration: Data("one".utf8))
        try owner.enable(configuration: Data("two".utf8))
        XCTAssertEqual(events, ["stop", "verify", "launch", "stop", "verify", "launch"])
        fail = true
        XCTAssertThrowsError(try owner.enable(configuration: Data("three".utf8)))
        XCTAssertEqual(owner.state, .failed)
        XCTAssertFalse(FileManager.default.fileExists(atPath: store.directory.appendingPathComponent("mcp-pins.json").path))
        owner.disable(); XCTAssertEqual(owner.state, .off)
    }
}
