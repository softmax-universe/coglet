import Foundation
import XCTest
import CogletSurface
import CogletTypes
import struct SoftmaxAppSurface.AppSurfaceProvisioning
import struct SoftmaxAppSurface.FaceWorkProvisioning
@testable import SoftmaxRuntime

private actor MockScreenSurfaceHandler: ExtensionSurfaceHandler {
    nonisolated let namespacePrefix = "screen."
    nonisolated let readOperations: Set<String> = ["screen.active_window"]
    nonisolated let actionOperations: Set<String> = ["screen.capture", "screen.document"]
    nonisolated let eventOperations: Set<String> = ["screen.frame_ready", "screen.revoked"]
    nonisolated let exclusiveResource: String? = nil

    var capturedActions: [(op: String, owner: String, actionID: String)] = []
    var emitCallback: (@Sendable (String, CBORValue) -> Void)?
    var acquired = 0
    var released = 0

    func captureReadSnapshot(owner: String) async throws -> [String: CBORValue] {
        [
            "screen.active_window": .map([
                CBORMapEntry("display_id", .unsigned(1)),
                CBORMapEntry("app_bundle_id", .text("com.apple.TextEdit")),
                CBORMapEntry("app_name", .text("TextEdit")),
                CBORMapEntry("window_title", .text("Notes")),
                CBORMapEntry("bounds", .map([
                    CBORMapEntry("display_id", .unsigned(1)),
                    CBORMapEntry("x", .unsigned(0)),
                    CBORMapEntry("y", .unsigned(0)),
                    CBORMapEntry("width", .unsigned(800)),
                    CBORMapEntry("height", .unsigned(600)),
                    CBORMapEntry("scale_milli", .unsigned(2000)),
                ])),
                CBORMapEntry("has_document_url", .boolean(false)),
                CBORMapEntry("private_window", .boolean(false)),
            ])
        ]
    }

    func performAction(operation: String, args: CBORValue, owner: String, actionID: String) async throws -> CBORValue {
        capturedActions.append((operation, owner, actionID))
        guard operation == "screen.capture" else { throw ExtensionSurfaceFailure.unsupported }
        return .map([
            CBORMapEntry("frame_id", .text(String(repeating: "a", count: 32))),
            CBORMapEntry("sha256", .text(String(repeating: "b", count: 64))),
            CBORMapEntry("mime", .text("image/png")),
            CBORMapEntry("width_px", .unsigned(800)),
            CBORMapEntry("height_px", .unsigned(600)),
            CBORMapEntry("bounds", .map([
                CBORMapEntry("display_id", .unsigned(1)),
                CBORMapEntry("x", .unsigned(0)),
                CBORMapEntry("y", .unsigned(0)),
                CBORMapEntry("width", .unsigned(800)),
                CBORMapEntry("height", .unsigned(600)),
                CBORMapEntry("scale_milli", .unsigned(2000)),
            ])),
            CBORMapEntry("app_bundle_id", .text("com.apple.TextEdit")),
            CBORMapEntry("window_title", .text("Notes")),
            CBORMapEntry("expires_ms", .unsigned(300_000)),
        ])
    }

    func attachEvents(_ emit: (@Sendable (String, CBORValue) -> Void)?) async {
        emitCallback = emit
    }

    func acquireResource(owner: String) async throws {
        acquired += 1
    }

    func releaseResource(owner: String) async {
        released += 1
    }
}

private actor MockOverlaySurfaceHandler: ExtensionSurfaceHandler {
    nonisolated let namespacePrefix = "overlay."
    nonisolated let readOperations: Set<String> = ["overlay.state"]
    nonisolated let actionOperations: Set<String> = ["overlay.point", "overlay.highlight", "overlay.card", "overlay.pause", "overlay.resume", "overlay.clear"]
    nonisolated let eventOperations: Set<String> = ["overlay.action", "overlay.dismissed"]
    nonisolated let exclusiveResource: String? = "overlay.surface"

    var capturedActions: [(op: String, owner: String, actionID: String)] = []
    var acquiredOwners: [String] = []
    var releasedOwners: [String] = []

    func captureReadSnapshot(owner: String) async throws -> [String: CBORValue] {
        [
            "overlay.state": .map([
                CBORMapEntry("visible", .boolean(false)),
                CBORMapEntry("paused", .boolean(false)),
                CBORMapEntry("display_ids", .array([.unsigned(1)])),
                CBORMapEntry("items", .array([])),
            ])
        ]
    }

    func performAction(operation: String, args: CBORValue, owner: String, actionID: String) async throws -> CBORValue {
        capturedActions.append((operation, owner, actionID))
        return .map([])
    }

    func attachEvents(_ emit: (@Sendable (String, CBORValue) -> Void)?) async {}

    func acquireResource(owner: String) async throws {
        acquiredOwners.append(owner)
    }

    func releaseResource(owner: String) async {
        releasedOwners.append(owner)
    }
}

final class RuntimeExtensionAndWorkTests: XCTestCase {
    private func repoRoot() -> URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent()
    }

    @MainActor func testScreenAndOverlayRequireInstalledNativeOwnersBeforeSpawn() async throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("ext-missing-owner-" + UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        addTeardownBlock { try? FileManager.default.removeItem(at: root) }

        let catalogsDir = repoRoot().appendingPathComponent("apps/softmax-mac/Resources/Catalogs")
        let screenJSON = try String(contentsOf: catalogsDir.appendingPathComponent("screen.catalog.v1.json"), encoding: .utf8)
        let owner = "coglet:" + String(repeating: "a", count: 64)
        let speech = "surface:" + String(repeating: "b", count: 64)
        let setup: [String: Any] = [
            "contract_profile": "surface-0.2",
            "manifest": [
                "id": owner,
                "subscriptions": ["screen.frame_ready"],
                "required_capabilities": ["screen.capture"],
                "exclusive_outputs": [String](),
            ],
        ]
        let cfg: [String: Any] = [
            "wal": root.appendingPathComponent("state.wal").path,
            "setup": setup,
            "trusted_extension_catalog": ["json": screenJSON, "sha256": AppSurfaceProvisioning.screenCatalogPin],
        ]
        try JSONSerialization.data(withJSONObject: cfg).write(to: root.appendingPathComponent("runtime.json"))
        try JSONSerialization.data(withJSONObject: ["surface": speech, "permitted_coglets": [owner]])
            .write(to: root.appendingPathComponent("binding.json"))

        let host = RuntimeHost(directory: root)
        addTeardownBlock { @MainActor in await host.stop() }
        await host.start()
        XCTAssertEqual(host.state, .error)
        XCTAssertTrue(host.errorMessage?.contains("Screen surface native owner not installed") == true, host.errorMessage ?? "")
        XCTAssertFalse(FileManager.default.fileExists(atPath: root.appendingPathComponent("state.wal").path))
    }

    @MainActor func testMultiCatalogScreenAndOverlayActionsRouteThroughCogletd() async throws {
        let source = try XCTUnwrap(ProcessInfo.processInfo.environment["SOFTMAX_ECHO_INSTALL"])
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("ext-live-" + UUID().uuidString)
        try FileManager.default.createDirectory(at: root.appendingPathComponent("surface"), withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        addTeardownBlock { try? FileManager.default.removeItem(at: root) }

        try Data(CBORCodec.encodeProfile(.map([]))).write(to: root.appendingPathComponent("surface/ledger.cbor"))
        try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: root.appendingPathComponent("surface/ledger.cbor").path)
        let installed = URL(fileURLWithPath: source)
        try FileManager.default.copyItem(at: installed.appendingPathComponent("binding.json"), to: root.appendingPathComponent("binding.json"))

        var configuration = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(contentsOf: installed.appendingPathComponent("runtime.json"))) as? [String: Any])
        var setup = try XCTUnwrap(configuration["setup"] as? [String: Any])
        var manifest = try XCTUnwrap(setup["manifest"] as? [String: Any])
        let owner = try XCTUnwrap(manifest["id"] as? String)
        let captureActionID = String(repeating: "c", count: 32)
        let overlayActionID = String(repeating: "d", count: 32)
        manifest["subscriptions"] = (manifest["subscriptions"] as? [String] ?? []) + ["screen.frame_ready", "screen.revoked", "overlay.action", "overlay.dismissed"]
        manifest["required_capabilities"] = (manifest["required_capabilities"] as? [String] ?? []) + ["screen.active_window", "screen.capture", "overlay.state", "overlay.point"]
        manifest["exclusive_outputs"] = (manifest["exclusive_outputs"] as? [String] ?? []) + ["overlay.surface"]
        setup["manifest"] = manifest
        setup["contract_profile"] = "surface-0.2"
        setup["initial_effect_ids"] = ["actions": [captureActionID, overlayActionID], "timers": [], "llm_requests": []]
        setup["initial_actions"] = [
            [
                "id": captureActionID,
                "coglet": owner,
                "capability": "screen.capture",
                "args": ["scope": "active_window", "settle_ms": 0, "max_edge_px": 1024],
                "deadline": 60_000_000,
                "correlation_id": captureActionID,
            ],
            [
                "id": overlayActionID,
                "coglet": owner,
                "capability": "overlay.point",
                "args": ["id": "pt1", "display_id": 1, "x_milli": 5000, "y_milli": 5000, "duration_ms": 500],
                "deadline": 60_000_000,
                "correlation_id": overlayActionID,
            ],
        ]
        let catalogsDir = repoRoot().appendingPathComponent("apps/softmax-mac/Resources/Catalogs")
        configuration["trusted_extension_catalogs"] = [
            [
                "json": try String(contentsOf: catalogsDir.appendingPathComponent("screen.catalog.v1.json"), encoding: .utf8),
                "sha256": AppSurfaceProvisioning.screenCatalogPin,
            ],
            [
                "json": try String(contentsOf: catalogsDir.appendingPathComponent("overlay.catalog.v1.json"), encoding: .utf8),
                "sha256": AppSurfaceProvisioning.overlayCatalogPin,
            ],
        ]
        configuration["setup"] = setup
        configuration["wal"] = root.appendingPathComponent("state.wal").path
        try JSONSerialization.data(withJSONObject: configuration, options: [.sortedKeys]).write(to: root.appendingPathComponent("runtime.json"))

        let screen = MockScreenSurfaceHandler()
        let overlay = MockOverlaySurfaceHandler()
        let host = RuntimeHost(directory: root)
        host.automaticallyPolls = false
        addTeardownBlock { @MainActor in await host.stop() }
        host.installScreenSurface(screen)
        host.installOverlaySurface(overlay)

        await host.start()
        XCTAssertEqual(host.state, .running, host.errorMessage ?? "")
        let acquiredOwners = await overlay.acquiredOwners
        XCTAssertEqual(acquiredOwners, [owner])

        let deadline = Date().addingTimeInterval(10)
        while Date() < deadline {
            await host.poll()
            XCTAssertEqual(host.state, .running, host.errorMessage ?? "")
            let sCount = await screen.capturedActions.count
            let oCount = await overlay.capturedActions.count
            if sCount > 0 && oCount > 0 { break }
            try await Task.sleep(for: .milliseconds(20))
        }
        let sActions = await screen.capturedActions.map(\.op)
        let oActions = await overlay.capturedActions.map(\.op)
        XCTAssertEqual(sActions, ["screen.capture"])
        XCTAssertEqual(oActions, ["overlay.point"])

        // Deliver a native event back into the runtime session cleanly.
        let emit = await screen.emitCallback
        emit?("screen.revoked", .map([CBORMapEntry("reason", .text("policy_disabled"))]))
        await host.poll()
        XCTAssertEqual(host.state, .running, host.errorMessage ?? "")

        await host.stop()
        XCTAssertEqual(host.state, .stopped)
        let releasedOwners = await overlay.releasedOwners
        let emitAfterStop = await screen.emitCallback
        XCTAssertEqual(releasedOwners, [owner])
        XCTAssertNil(emitAfterStop)

        // Rapid restart must await prior extension teardown before re-acquiring resources and events.
        await host.restart()
        XCTAssertEqual(host.state, .running, host.errorMessage ?? "")
        let reacquiredOwners = await overlay.acquiredOwners
        let emitAfterRestart = await screen.emitCallback
        XCTAssertEqual(reacquiredOwners, [owner, owner])
        XCTAssertNotNil(emitAfterRestart)
        await host.stop()
    }

    #if COGLET_RUNTIME_TEST_HOOKS
    @MainActor func testDualBindingFaceWorkSpawnsAndSupervisesWorkHub() async throws {
        let source = try XCTUnwrap(ProcessInfo.processInfo.environment["SOFTMAX_ECHO_INSTALL"])
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("face-work-live-" + UUID().uuidString)
        let hubDir = root.appendingPathComponent("hub")
        try FileManager.default.createDirectory(at: root.appendingPathComponent("surface"), withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        try FileManager.default.createDirectory(at: hubDir, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        addTeardownBlock { try? FileManager.default.removeItem(at: root) }

        try Data(CBORCodec.encodeProfile(.map([]))).write(to: root.appendingPathComponent("surface/ledger.cbor"))
        try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: root.appendingPathComponent("surface/ledger.cbor").path)
        let installed = URL(fileURLWithPath: source)
        let bindingData = try Data(contentsOf: installed.appendingPathComponent("binding.json"))
        try bindingData.write(to: root.appendingPathComponent("binding.json"))
        let bindingObj = try XCTUnwrap(JSONSerialization.jsonObject(with: bindingData) as? [String: Any])
        let speech = try XCTUnwrap(bindingObj["surface"] as? String)

        var configuration = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(contentsOf: installed.appendingPathComponent("runtime.json"))) as? [String: Any])
        var setup = try XCTUnwrap(configuration["setup"] as? [String: Any])
        var manifest = try XCTUnwrap(setup["manifest"] as? [String: Any])
        let owner = try XCTUnwrap(manifest["id"] as? String)
        let router = "surface:" + String(repeating: "c", count: 64)
        let executor = "coglet:" + String(repeating: "d", count: 64)
        let work: [String: Any] = [
            "catalog_sha256": FaceWorkProvisioning.catalogPin,
            "speech_source": speech,
            "router_source": router,
            "executor": executor,
            "timeout_us": 1_000_000,
        ]
        let workBytes = try JSONSerialization.data(withJSONObject: work)
        var initialFiles = (setup["initial_files"] as? [String: Any]) ?? [:]
        initialFiles[FaceWorkProvisioning.path] = workBytes.map { String(format: "%02x", $0) }.joined()
        setup["initial_files"] = initialFiles
        manifest["subscriptions"] = ["speech.start", "speech.partial", "speech.end", "speech.barge_in", "action.outcome", "speech.position", "speech.work_intent", "speech.work_done", "intent.report"]
        manifest["required_capabilities"] = ["speech.speak_chunk", "speech.session_open", "speech.session_close", "speech.work_result", "speech.work_state", "intent.request", "intent.cancel"]
        setup["manifest"] = manifest

        let catalog = try String(contentsOf: repoRoot().appendingPathComponent("spec/catalogs/intent.catalog.v1.json"), encoding: .utf8)
        configuration["setup"] = setup
        configuration["trusted_extension_catalog"] = ["json": catalog, "sha256": FaceWorkProvisioning.catalogPin]
        configuration["wal"] = root.appendingPathComponent("state.wal").path
        try JSONSerialization.data(withJSONObject: configuration, options: [.sortedKeys]).write(to: root.appendingPathComponent("runtime.json"))

        try JSONSerialization.data(withJSONObject: ["surface": router, "permitted_coglets": [owner]])
            .write(to: root.appendingPathComponent("router_binding.json"))
        try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: root.appendingPathComponent("router_binding.json").path)

        // Lightweight supervised work-hub fixture verifying exact CLI args, socket presence, readiness, and teardown.
        let fakeHub = root.appendingPathComponent("fake-coglet-hub.sh")
        let argsOut = root.appendingPathComponent("hub-args.txt")
        let hubScript = """
        #!/bin/bash
        set -euo pipefail
        printf '%s\\n' "$@" > "\(argsOut.path)"
        echo '{"hub":"test-hub-id"}'
        trap 'exit 0' INT TERM
        while true; do sleep 1; done
        """
        try hubScript.write(to: fakeHub, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: fakeHub.path)

        let workRouterCfg: [String: Any] = [
            "hub_state_dir": hubDir.path,
            "peering": [
                "links": [["household": String(repeating: "7", count: 32), "local_router": "hub:" + String(repeating: "a", count: 64), "remote_router": "hub:" + String(repeating: "b", count: 64), "attending": "hub:" + String(repeating: "a", count: 64)]],
                "drive": ["epoch": String(repeating: "0", count: 32), "initial_logical_us": 1000, "peers": [String: Any]()],
            ],
            "lifetime_s": 60,
            "grant_ttl_us": 30_000_000,
        ]
        try JSONSerialization.data(withJSONObject: workRouterCfg).write(to: root.appendingPathComponent("work_router.json"))
        try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: root.appendingPathComponent("work_router.json").path)

        let previousHubHelper = ProcessInfo.processInfo.environment["COGLET_HUB_HELPER"]
        setenv("COGLET_HUB_HELPER", fakeHub.path, 1)
        defer {
            if let previousHubHelper {
                setenv("COGLET_HUB_HELPER", previousHubHelper, 1)
            } else {
                unsetenv("COGLET_HUB_HELPER")
            }
        }

        let host = RuntimeHost(directory: root)
        host.automaticallyPolls = false
        addTeardownBlock { @MainActor in await host.stop() }
        await host.start()
        XCTAssertEqual(host.state, .running, host.errorMessage ?? "")
        let loggedArgs = try String(contentsOf: argsOut, encoding: .utf8).components(separatedBy: .newlines).filter { !$0.isEmpty }
        XCTAssertEqual(loggedArgs.first, "serve")
        let serveConfigURL = root.appendingPathComponent("helper/work_hub_config.json")
        XCTAssertTrue(FileManager.default.fileExists(atPath: serveConfigURL.path))
        let serveObj = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(contentsOf: serveConfigURL)) as? [String: Any])
        let adapterObj = try XCTUnwrap(serveObj["work_adapter"] as? [String: Any])
        XCTAssertEqual(adapterObj["role"] as? String, "Origin")
        let peeringObj = try XCTUnwrap(serveObj["peering"] as? [String: Any])
        let driveObj = try XCTUnwrap(peeringObj["drive"] as? [String: Any])
        XCTAssertNotEqual(driveObj["epoch"] as? String, String(repeating: "0", count: 32))
        await host.stop()
        XCTAssertEqual(host.state, .stopped)
    }

    @MainActor func testDualBindingRealCogletHubBinaryStartsAndRestartsCleanly() async throws {
        let source = try XCTUnwrap(ProcessInfo.processInfo.environment["SOFTMAX_ECHO_INSTALL"])
        let hubExe = try XCTUnwrap(ProcessInfo.processInfo.environment["COGLET_HUB_HELPER"])
        let root = FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent("Library/Caches/fwr-" + String(UUID().uuidString.prefix(8)), isDirectory: true)
        let hubDir = root.appendingPathComponent("hub")
        try FileManager.default.createDirectory(at: root.appendingPathComponent("surface"), withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        try FileManager.default.createDirectory(at: hubDir, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: root.path)
        addTeardownBlock { try? FileManager.default.removeItem(at: root) }

        func runHub(_ args: [String]) throws -> [String: Any] {
            let p = Process(), out = Pipe(), err = Pipe()
            p.executableURL = URL(fileURLWithPath: hubExe)
            p.arguments = args
            p.standardOutput = out; p.standardError = err
            try p.run(); p.waitUntilExit()
            let stdoutData = out.fileHandleForReading.readDataToEndOfFile()
            let stderrStr = String(decoding: err.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
            XCTAssertEqual(p.terminationStatus, 0, "coglet-hub \(args) failed: \(stderrStr)")
            return try XCTUnwrap(JSONSerialization.jsonObject(with: stdoutData) as? [String: Any])
        }

        let localHub = try XCTUnwrap(runHub(["identity", hubDir.path])["hub"] as? String)
        let faceKeyURL = hubDir.appendingPathComponent("face.key")
        let owner = try XCTUnwrap(runHub(["coglet-identity", faceKeyURL.path])["coglet"] as? String)
        let remoteHub = String(repeating: "b", count: 64)
        let executor = "coglet:" + String(repeating: "d", count: 64)
        let household = String(repeating: "7", count: 32)
        let speech = "surface:" + String(repeating: "e", count: 64)
        let router = "surface:" + String(repeating: "c", count: 64)

        let pinFile = hubDir.appendingPathComponent("pin.json")
        let pinPayload: [String: Any] = [
            "role": "Origin",
            "household": household,
            "local_router": "hub:" + localHub,
            "remote_router": "hub:" + remoteHub,
            "attending": "hub:" + remoteHub,
            "origin": owner,
            "owner": owner,
            "executor": executor,
            "send_actor": localHub,
            "recv_actor": remoteHub,
            "coglet_key_path": faceKeyURL.path,
        ]
        try JSONSerialization.data(withJSONObject: pinPayload).write(to: pinFile)
        try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: pinFile.path)
        _ = try runHub(["pin-work", hubDir.path, pinFile.path])
        try? FileManager.default.removeItem(at: pinFile)

        try Data(CBORCodec.encodeProfile(.map([]))).write(to: root.appendingPathComponent("surface/ledger.cbor"))
        try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: root.appendingPathComponent("surface/ledger.cbor").path)
        let installed = URL(fileURLWithPath: source)
        try JSONSerialization.data(withJSONObject: ["surface": speech, "permitted_coglets": [owner]])
            .write(to: root.appendingPathComponent("binding.json"))
        try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: root.appendingPathComponent("binding.json").path)

        var configuration = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(contentsOf: installed.appendingPathComponent("runtime.json"))) as? [String: Any])
        var setup = try XCTUnwrap(configuration["setup"] as? [String: Any])
        var manifest = try XCTUnwrap(setup["manifest"] as? [String: Any])
        manifest["id"] = owner
        manifest["subscriptions"] = ["speech.start", "speech.partial", "speech.end", "speech.barge_in", "action.outcome", "speech.position", "speech.work_intent", "speech.work_done", "intent.report"]
        manifest["required_capabilities"] = ["speech.speak_chunk", "speech.session_open", "speech.session_close", "speech.work_result", "speech.work_state", "intent.request", "intent.cancel"]
        setup["manifest"] = manifest
        var initialFiles = (setup["initial_files"] as? [String: Any]) ?? [:]
        initialFiles["/code/face/identity.json"] = try JSONSerialization.data(withJSONObject: ["coglet": owner]).map { String(format: "%02x", $0) }.joined()
        initialFiles[FaceWorkProvisioning.path] = try JSONSerialization.data(withJSONObject: [
            "catalog_sha256": FaceWorkProvisioning.catalogPin,
            "speech_source": speech,
            "router_source": router,
            "executor": executor,
            "timeout_us": 1_000_000,
        ]).map { String(format: "%02x", $0) }.joined()
        setup["initial_files"] = initialFiles
        let catalog = try String(contentsOf: repoRoot().appendingPathComponent("spec/catalogs/intent.catalog.v1.json"), encoding: .utf8)
        configuration["setup"] = setup
        configuration["trusted_extension_catalog"] = ["json": catalog, "sha256": FaceWorkProvisioning.catalogPin]
        configuration["wal"] = root.appendingPathComponent("state.wal").path
        try JSONSerialization.data(withJSONObject: configuration, options: [.sortedKeys]).write(to: root.appendingPathComponent("runtime.json"))
        try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: root.appendingPathComponent("runtime.json").path)

        try JSONSerialization.data(withJSONObject: ["surface": router, "permitted_coglets": [owner]])
            .write(to: root.appendingPathComponent("router_binding.json"))
        try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: root.appendingPathComponent("router_binding.json").path)

        let workRouterCfg: [String: Any] = [
            "hub_state_dir": hubDir.path,
            "peering": [
                "links": [["household": household, "local_router": "hub:" + localHub, "remote_router": "hub:" + remoteHub, "attending": "hub:" + remoteHub]],
                "drive": [
                    "epoch": String(repeating: "0", count: 32),
                    "initial_logical_us": 1000,
                    "peers": ["hub:" + remoteHub: ["receiver_clock_offset": 0, "addresses": [String]()]],
                ],
            ],
            "lifetime_s": 60,
            "grant_ttl_us": 30_000_000,
        ]
        try JSONSerialization.data(withJSONObject: workRouterCfg).write(to: root.appendingPathComponent("work_router.json"))
        try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: root.appendingPathComponent("work_router.json").path)

        let host = RuntimeHost(directory: root)
        host.automaticallyPolls = false
        addTeardownBlock { @MainActor in await host.stop() }
        await host.start()
        if host.state != .running {
            let hubLog = (try? String(contentsOf: root.appendingPathComponent("logs/work-hub.log"), encoding: .utf8)) ?? "<none>"
            let helperLog = (try? String(contentsOf: root.appendingPathComponent("logs/runtime-helper.log"), encoding: .utf8)) ?? "<none>"
            let rtText = (try? String(contentsOf: root.appendingPathComponent("runtime.json"), encoding: .utf8)) ?? "<none>"
            let bText = (try? String(contentsOf: root.appendingPathComponent("binding.json"), encoding: .utf8)) ?? "<none>"
            XCTFail("state=\(host.state) err=\(host.errorMessage ?? "") root=\(root.standardizedFileURL) owner=\(owner) wal=\(root.appendingPathComponent("state.wal").path) binding=\(bText) rtPrefix=\(rtText.prefix(300)) hubLog=\(hubLog) helperLog=\(helperLog)")
        }
        XCTAssertEqual(host.state, .running, host.errorMessage ?? "")
        func installedClock() throws -> RuntimeWorkClockMapping {
            let data = try Data(contentsOf: root.appendingPathComponent("helper/work_hub_config.json"))
            let config = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
            let adapter = try XCTUnwrap(config["work_adapter"] as? [String: Any])
            let peering = try XCTUnwrap(config["peering"] as? [String: Any])
            let drive = try XCTUnwrap(peering["drive"] as? [String: Any])
            let logical = try XCTUnwrap(adapter["runtime_epoch_at_start_us"] as? NSNumber).uint64Value
            let native = try XCTUnwrap(adapter["runtime_continuous_at_sample_us"] as? NSNumber).uint64Value
            XCTAssertEqual((drive["initial_logical_us"] as? NSNumber)?.uint64Value, logical)
            XCTAssertEqual((drive["runtime_continuous_at_sample_us"] as? NSNumber)?.uint64Value, native)
            return RuntimeWorkClockMapping(runtimeUS: logical, continuousUS: native)
        }
        let firstClock = try installedClock()
        await host.restart()
        XCTAssertEqual(host.state, .running, host.errorMessage ?? "")
        let recoveredClock = try installedClock()
        XCTAssertGreaterThan(recoveredClock.continuousUS, firstClock.continuousUS)
        XCTAssertEqual(try firstClock.runtime(at: recoveredClock.continuousUS), recoveredClock.runtimeUS,
            "a real helper restart must preserve the original durable epoch, including downtime")
        await host.stop()
        XCTAssertEqual(host.state, .stopped)
    }
    #endif
}
