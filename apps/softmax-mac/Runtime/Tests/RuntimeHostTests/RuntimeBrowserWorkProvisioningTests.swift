import Foundation
import Darwin
import XCTest
import CryptoKit
import CogletSurface
import SoftmaxAppSurface
import SoftmaxCore
@testable import SoftmaxRuntime

/// Native provisioning only. No browser, provider, registration or grants are
/// fabricated by these fixtures; actual startup must refuse before helper entry.
final class RuntimeBrowserWorkProvisioningTests: XCTestCase {
    private let owner = "coglet:" + String(repeating: "a", count: 64)
    private let executor = "coglet:" + String(repeating: "d", count: 64)
    private let speech = "surface:" + String(repeating: "b", count: 64)
    private let router = "surface:" + String(repeating: "c", count: 64)
    private let adapter = "surface:" + String(repeating: "e", count: 64)
    private let wasm = Data([0, 97, 115, 109, 1, 0, 0, 0])
    private var repository: URL {
        URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
    }
    private func bytes(_ value: Any) throws -> Data { try JSONSerialization.data(withJSONObject: value, options: [.sortedKeys]) }
    private func hex(_ data: Data) -> String { data.map { String(format: "%02x", $0) }.joined() }
    private func binding() -> [String: Any] {
        ["role": "browser-work/v1", "browser_executor": executor, "browser_adapter": adapter,
         "wasm_sha256": hex(Data(SHA256.hash(data: wasm))), "generation": 1,
         "intent_catalog_sha256": FaceWorkProvisioning.browserIntentPin,
         "browser_catalog_sha256": FaceWorkProvisioning.browserCatalogPin]
    }
    private func catalogs() throws -> [[String: String]] {
        try [("spec/catalogs/intent.catalog.v2.json", FaceWorkProvisioning.browserIntentPin),
             ("spec/catalogs/browser.catalog.v1.json", FaceWorkProvisioning.browserCatalogPin)].map {
            ["json": try String(contentsOf: repository.appendingPathComponent($0.0), encoding: .utf8), "sha256": $0.1]
        }
    }
    private func configuration(face: Bool, binding: [String: Any]? = nil) throws -> [String: Any] {
        let b = binding ?? self.binding()
        let record: [String: Any] = face
            ? ["catalog_sha256": FaceWorkProvisioning.browserIntentPin, "speech_source": speech,
               "router_source": router, "executor": executor, "timeout_us": 1_000_000, "browser": b]
            : ["binding": b, "owner": owner, "router_source": router, "origins": ["https://example.com"]]
        let required = face ? ["intent.request", "intent.cancel", "speech.work_result", "speech.work_state"]
            : ["intent.complete", "browser.open", "browser.keep"]
        let subscriptions = face ? ["intent.report", "speech.work_intent", "speech.work_done", "action.outcome"]
            : ["intent.assign", "browser.stopped", "action.outcome"]
        return ["setup": ["contract_profile": "surface-0.2", "manifest": ["id": face ? owner : executor,
            "required_capabilities": required, "subscriptions": subscriptions, "exclusive_outputs": [String]()],
            "initial_files": [face ? FaceWorkProvisioning.path : "/code/browser-work/config.json": hex(try bytes(record)),
                              "/code/bin/step.wasm": hex(wasm)]], "trusted_extension_catalogs": try catalogs()]
    }
    private func editSetup(_ config: inout [String: Any], _ edit: (inout [String: Any]) throws -> Void) rethrows {
        var setup = config["setup"] as! [String: Any]; try edit(&setup); config["setup"] = setup
    }
    private func installedSelection(_ root: URL, lifetime: Any = 2000) throws -> RuntimeInstalledBrowserSelection {
        let url = root.appendingPathComponent("installed.json")
        let config: [String: Any] = ["origin": ["target": owner], "executor": ["target": executor],
                                   "binding": binding(), "lifetime_ms": lifetime]
        try bytes(config).write(to: url)
        try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: url.path)
        return try RuntimeInstalledBrowserSelection(configURL: url,
            speechConfiguration: bytes(configuration(face: true)), speechIdentity: speech, owner: owner,
            browserConfiguration: bytes(configuration(face: false)), browserIdentity: adapter, browserOwner: executor)
    }
    func testInstalledBootstrapIsClosedBoundedAndStdinOnly() throws {
        let bootstrap = RuntimeBrowserBootstrap(provider: "openai", token: "fixture", model: "fixture-model", session: "fixture-session")
        let record = try bootstrap.record()
        XCTAssertEqual(record.last, 10)
        let value = try JSONSerialization.jsonObject(with: record) as! [String: Any]
        XCTAssertEqual(Set(value.keys), ["provider", "token", "model", "session"])
        for bad in ["", "line\nbreak", String(repeating: "a", count: 8193)] {
            XCTAssertThrowsError(try RuntimeBrowserBootstrap(provider: "openai", token: bad, model: "m", session: "s").record())
        }
        XCTAssertThrowsError(try RuntimeBrowserBootstrap(provider: "other", token: "t", model: "m", session: "s").record())
    }
    func testInstalledSelectionRequiresProtectedExactPairAndFiniteLifetime() throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        let selection = try installedSelection(root)
        XCTAssertEqual(selection.origin, owner); XCTAssertEqual(selection.executor, executor)
        XCTAssertEqual(selection.lifetimeUS, 2_000_000)
        for bad in [0, 30_001, true, 1.5] as [Any] { XCTAssertThrowsError(try installedSelection(root, lifetime: bad)) }
        _ = try installedSelection(root)
        try FileManager.default.setAttributes([.posixPermissions: 0o644], ofItemAtPath: selection.configURL.path)
        XCTAssertThrowsError(try RuntimeInstalledBrowserSelection(configURL: selection.configURL,
            speechConfiguration: bytes(configuration(face: true)), speechIdentity: speech, owner: owner,
            browserConfiguration: bytes(configuration(face: false)), browserIdentity: adapter, browserOwner: executor))
    }
    /// Spawn/readiness/process custody fixture, NOT native enrollment or signed
    /// managed-service acceptance. The shell cannot drive browser effects.
    func testOriginalChildClockAcquisitionAndReapPrecedeMailboxRetirement() throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        let selection = try installedSelection(root)
        var original: RuntimeHelperProcess?
        let process = try RuntimeInstalledBrowserProcess(selection: selection,
            bootstrap: .init(provider: "openai", token: "fixture", model: "m", session: "s")) { input, output, control, surface, admin in
            let clock: [String: Any] = ["stage": "clock", "origin": owner, "executor": executor,
                "speech_source": speech, "browser_source": adapter, "anchor": String(repeating: "a", count: 64),
                "instance": String(repeating: "b", count: 64), "runtime_us": 1000,
                "continuous_us": try runtimeContinuousMicros()]
            let line = String(data: try bytes(clock), encoding: .utf8)!
            let child = try RuntimeHelperProcess.spawn(executable: URL(fileURLWithPath: "/bin/sh"),
                arguments: ["-c", "read bootstrap; printf '%s\\n' \"$1\"; exec /bin/sleep 5", "clock-fixture", line],
                root: root, log: root.appendingPathComponent("child.log"), lockFD: nil,
                stdoutPipeWriteFD: output.child, stdinFD: input.child, browserControl: control,
                browserSurface: surface, browserAdministrator: admin, onExit: { _ in })
            original = child; return child
        }
        XCTAssertTrue(try XCTUnwrap(original).isAlive)
        XCTAssertFalse(process.mailbox.isControlClosed)
        try process.mailbox.activate(incarnation: 1, epoch: 1,
            grant: .init(owner: executor, operations: InstalledBrowserSurfaceStream.operationNames, expires: process.deadline))
        process.mailbox.observe(operation: "browser.stopped", payload: [0xa0])
        // Native Stop reaps synchronously, without waiting for actor/SDK pump.
        XCTAssertFalse(try XCTUnwrap(original).isAlive)
        process.close()
        XCTAssertThrowsError(try process.mailbox.activate(incarnation: 1, epoch: 1,
            grant: .init(owner: executor, operations: InstalledBrowserSurfaceStream.operationNames, expires: process.deadline)))
        XCTAssertThrowsError(try process.pump())
        process.close()
    }
    func testOriginalChildMalformedClockIsReapedBeforeInitThrows() throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        let selection = try installedSelection(root)
        var original: RuntimeHelperProcess?
        XCTAssertThrowsError(try RuntimeInstalledBrowserProcess(selection: selection,
            bootstrap: .init(provider: "openai", token: "fixture", model: "m", session: "s")) { input, output, control, surface, admin in
            let child = try RuntimeHelperProcess.spawn(executable: URL(fileURLWithPath: "/bin/sh"),
                arguments: ["-c", "read bootstrap; printf '{}\\n'; exec /bin/sleep 5"],
                root: root, log: root.appendingPathComponent("child.log"), lockFD: nil,
                stdoutPipeWriteFD: output.child, stdinFD: input.child, browserControl: control,
                browserSurface: surface, browserAdministrator: admin, onExit: { _ in })
            original = child; return child
        })
        XCTAssertFalse(try XCTUnwrap(original).isAlive)
    }
    func testRejectedCredentialRecordSurvivesImmediateHostExit() throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        let selection = try installedSelection(root)
        var original: RuntimeHelperProcess?
        XCTAssertThrowsError(try RuntimeInstalledBrowserProcess(selection: selection,
            bootstrap: .init(provider: "openai", token: "fixture", model: "m", session: "s")) { input, output, control, surface, admin in
            let child = try RuntimeHelperProcess.spawn(executable: URL(fileURLWithPath: "/bin/sh"),
                arguments: ["-c", "read bootstrap; printf '{\"stage\":\"credential_rejected\"}\\n'; exit 1"],
                root: root, log: root.appendingPathComponent("child.log"), lockFD: nil,
                stdoutPipeWriteFD: output.child, stdinFD: input.child, browserControl: control,
                browserSurface: surface, browserAdministrator: admin, onExit: { _ in })
            original = child; return child
        }) { XCTAssertTrue($0 is RuntimeBrowserCredentialRejected, "\($0)") }
        XCTAssertFalse(try XCTUnwrap(original).isAlive)
    }
    func testExplicitV2FaceCompositionDoesNotGrantConsumerOperations() throws {
        let p = try RuntimeSurfaceProvision(configuration: bytes(configuration(face: true)))
        XCTAssertNotNil(p.faceWork?.browser); XCTAssertNotNil(p.browserWork)
        XCTAssertFalse(p.enablesBrowser)
        XCTAssertTrue(p.operationNames.contains("intent.request"))
        for op in ["intent.assign", "intent.complete", "browser.open", "browser.keep", "browser.commit", "browser.sensitive"] {
            XCTAssertFalse(p.operationNames.contains(op), op)
        }
        XCTAssertNoThrow(try p.validateBinding(surface: speech, coglet: owner))
        XCTAssertThrowsError(try p.validateBinding(surface: adapter, coglet: owner))
    }
    func testIndependentConsumerManifestAndExactArtifactBinding() throws {
        var config = try configuration(face: false)
        // Optional actual compiled artifact probe. Missing/bad explicit paths fail,
        // never fall back to the small syntax fixture when an operator selects it.
        if let path = ProcessInfo.processInfo.environment["L4A_CONSUMER_WASM"] {
            let compiled = try Data(contentsOf: URL(fileURLWithPath: path))
            XCTAssertGreaterThan(compiled.count, 8)
            var b = binding(); b["wasm_sha256"] = hex(Data(SHA256.hash(data: compiled)))
            config = try configuration(face: false, binding: b)
            editSetup(&config) { setup in
                var files = setup["initial_files"] as! [String: Any]; files["/code/bin/step.wasm"] = hex(compiled); setup["initial_files"] = files
            }
            print("L4a actual compiled artifact sha256=\(b["wasm_sha256"]!) config_sha256=\(hex(Data(SHA256.hash(data: try bytes(config)))))")
        }
        let p = try RuntimeSurfaceProvision(configuration: bytes(config))
        XCTAssertNil(p.faceWork); XCTAssertTrue(p.enablesBrowser)
        XCTAssertEqual(p.operationNames, ["intent.assign", "intent.complete", "browser.open", "browser.keep", "browser.stopped"])
        XCTAssertEqual(p.resources, [])
        XCTAssertNoThrow(try p.validateBinding(surface: adapter, coglet: executor))
        XCTAssertThrowsError(try p.validateBinding(surface: speech, coglet: executor))
        XCTAssertThrowsError(try p.validateBinding(surface: adapter, coglet: owner))
    }
    func testTamperedBindingFieldsAndMissingGenerationAreRefused() throws {
        for (key, value) in [("role", "browser-work/v2"), ("browser_executor", "*"), ("wasm_sha256", "bad"),
                             ("browser_adapter", "hub:" + String(repeating: "e", count: 64)),
                             ("intent_catalog_sha256", FaceWorkProvisioning.catalogPin),
                             ("browser_catalog_sha256", String(repeating: "0", count: 64)), ("extra", "no")] {
            var b = binding(); b[key] = value
            for face in [true, false] { XCTAssertThrowsError(try RuntimeSurfaceProvision(configuration: bytes(configuration(face: face, binding: b))), key) }
        }
        for n in [0, -1, true, 1.5, "1", NSNull()] as [Any] {
            var b = binding(); b["generation"] = n
            XCTAssertThrowsError(try RuntimeSurfaceProvision(configuration: bytes(configuration(face: true, binding: b))))
        }
        var b = binding(); b.removeValue(forKey: "generation")
        XCTAssertThrowsError(try RuntimeSurfaceProvision(configuration: bytes(configuration(face: true, binding: b))))
        b = binding(); b["browser_executor"] = owner
        XCTAssertThrowsError(try RuntimeSurfaceProvision(configuration: bytes(configuration(face: true, binding: b))))
        let c = try configuration(face: true)
        let setup = c["setup"] as! [String: Any], files = setup["initial_files"] as! [String: String]
        let encoded = Array(files[FaceWorkProvisioning.path]!.utf8)
        let raw = String(decoding: try stride(from: 0, to: encoded.count, by: 2).map {
            try XCTUnwrap(UInt8(String(decoding: encoded[$0...($0 + 1)], as: UTF8.self), radix: 16))
        }, as: UTF8.self)
        for number in ["1.0", "1e0", "18446744073709551616"] {
            XCTAssertThrowsError(try FaceWorkProvisioning(json: Data(raw.replacingOccurrences(of: "\"generation\":1", with: "\"generation\":\(number)").utf8)), number)
        }
        XCTAssertEqual(try FaceWorkProvisioning(json: Data(raw.replacingOccurrences(of: "\"generation\":1", with: "\"generation\":18446744073709551615").utf8)).browser?.generation, UInt64.max)
    }
    func testArtifactTamperingMixedSessionsAndCatalogBytesFailClosed() throws {
        var c = try configuration(face: false)
        editSetup(&c) { setup in
            var files = setup["initial_files"] as! [String: Any]; files["/code/bin/step.wasm"] = "0061736d0100000000"; setup["initial_files"] = files
        }
        XCTAssertThrowsError(try RuntimeSurfaceProvision(configuration: bytes(c)))
        for face in [true, false] {
            c = try configuration(face: face)
            var records = c["trusted_extension_catalogs"] as! [[String: String]]
            records[0]["json"]! += " "
            c["trusted_extension_catalogs"] = records
            XCTAssertThrowsError(try RuntimeSurfaceProvision(configuration: bytes(c)))
            c = try configuration(face: face); records = try catalogs()
            records[0] = ["json": try String(contentsOf: repository.appendingPathComponent("spec/catalogs/intent.catalog.v1.json"), encoding: .utf8), "sha256": FaceWorkProvisioning.catalogPin]
            c["trusted_extension_catalogs"] = records
            XCTAssertThrowsError(try RuntimeSurfaceProvision(configuration: bytes(c)))
            c = try configuration(face: face); c["trusted_extension_catalogs"] = Array(try catalogs().prefix(1))
            XCTAssertThrowsError(try RuntimeSurfaceProvision(configuration: bytes(c)))
        }
    }
    func testNoInferredGrantsAndNoSensitiveOrPageExportWidening() throws {
        for op in ["browser.commit", "browser.sensitive", "browser.extract", "browser.screenshot", "browser.eval", "intent.request"] {
            var c = try configuration(face: false)
            editSetup(&c) { setup in
                var m = setup["manifest"] as! [String: Any]; var r = m["required_capabilities"] as! [String]; r.append(op); m["required_capabilities"] = r; setup["manifest"] = m
            }
            XCTAssertThrowsError(try RuntimeSurfaceProvision(configuration: bytes(c)), op)
        }
        for face in [true, false] {
            var c = try configuration(face: face)
            editSetup(&c) { setup in
                var m = setup["manifest"] as! [String: Any]; m["required_capabilities"] = [String](); setup["manifest"] = m
            }
            XCTAssertThrowsError(try RuntimeSurfaceProvision(configuration: bytes(c)))
        }
    }
    func testDuplicateEscapedKeysAndMixedProvisioningSlotsAreRefused() throws {
        for face in [true, false] {
            var c = try configuration(face: face)
            try editSetup(&c) { setup in
                var files = setup["initial_files"] as! [String: Any]
                let slot = face ? FaceWorkProvisioning.path : "/code/browser-work/config.json"
                let encoded = Array((files[slot] as! String).utf8)
                let decoded = try stride(from: 0, to: encoded.count, by: 2).map {
                    try XCTUnwrap(UInt8(String(decoding: encoded[$0...($0 + 1)], as: UTF8.self), radix: 16))
                }
                let raw = String(decoding: decoded, as: UTF8.self)
                files[slot] = hex(Data(raw.replacingOccurrences(of: "\"generation\":1", with: "\"generation\":0,\"gener\\u0061tion\":1").utf8))
                setup["initial_files"] = files
            }
            XCTAssertThrowsError(try RuntimeSurfaceProvision(configuration: bytes(c)))
        }
        var c = try configuration(face: false)
        editSetup(&c) { setup in
            var files = setup["initial_files"] as! [String: Any]; files[FaceWorkProvisioning.path] = "7b7d"; setup["initial_files"] = files
        }
        XCTAssertThrowsError(try RuntimeSurfaceProvision(configuration: bytes(c)))
        XCTAssertThrowsError(try ClosedWorkJSON.object(Data("{\"setup\":{},\"set\\u0075p\":{}}".utf8)))
        XCTAssertNoThrow(try ClosedWorkJSON.object(Data("{\"a\":[{\"x\":1},{\"x\":2}],\"b\":\"{}: \\\"quoted\\\"\"}".utf8)))
    }
    @MainActor func testConfigurationAloneCannotLaunchNativeBrowserWork() async throws {
        for face in [true, false] {
            let root = FileManager.default.temporaryDirectory.appendingPathComponent("browser-provision-" + UUID().uuidString)
            try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
            addTeardownBlock { try? FileManager.default.removeItem(at: root) }
            var c = try configuration(face: face); c["wal"] = root.appendingPathComponent("state.wal").path
            try bytes(c).write(to: root.appendingPathComponent("runtime.json"))
            try bytes(["surface": face ? speech : adapter, "permitted_coglets": [face ? owner : executor]])
                .write(to: root.appendingPathComponent("binding.json"))
            let host = RuntimeHost(directory: root)
            await host.start()
            XCTAssertEqual(host.state, .error)
            XCTAssertTrue(host.errorMessage?.contains("separately authenticated registration and authorized native bridge") == true, host.errorMessage ?? "missing refusal")
            XCTAssertFalse(FileManager.default.fileExists(atPath: root.appendingPathComponent("helper/setup.json").path))
            XCTAssertFalse(FileManager.default.fileExists(atPath: root.appendingPathComponent("state.wal").path))
            await host.stop()
        }
    }
}
