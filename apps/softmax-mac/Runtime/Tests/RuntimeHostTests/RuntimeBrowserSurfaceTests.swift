import Foundation
import XCTest
import CogletSurface
import CogletTypes
import SoftmaxCore
@testable import SoftmaxRuntime

private final class FenceRecorder: @unchecked Sendable {
    private let lock = NSLock()
    private var values: [BrowserSurfaceFence] = []
    private var running = true
    private var executed = 0
    func record(_ fence: BrowserSurfaceFence) { lock.lock(); values.append(fence); lock.unlock() }
    var fences: [BrowserSurfaceFence] { lock.lock(); defer { lock.unlock() }; return values }
    var count: Int { lock.lock(); defer { lock.unlock() }; return executed }
    func didExecute() { lock.lock(); executed += 1; lock.unlock() }
}

/// Real cogletd helper (WAMR over the private socket) and the production RuntimeHost with a FAKE
/// native executor behind the Core mailbox. Not the extension, not BrowserBridgeAdapter, not the app.
final class RuntimeBrowserSurfaceTests: XCTestCase {
    @MainActor func testBrowserCatalogActionFlowsThroughMailboxAndKillFencesNativeOwner() async throws {
        let source = try XCTUnwrap(ProcessInfo.processInfo.environment["SOFTMAX_ECHO_INSTALL"])
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("browser-host-" + UUID().uuidString)
        try FileManager.default.createDirectory(at: root.appendingPathComponent("surface"), withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        addTeardownBlock { try? FileManager.default.removeItem(at: root) }
        try Data(CogletTypes.CBORCodec.encodeProfile(.map([]))).write(to: root.appendingPathComponent("surface/ledger.cbor"))
        try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: root.appendingPathComponent("surface/ledger.cbor").path)
        let installed = URL(fileURLWithPath: source)
        try FileManager.default.copyItem(at: installed.appendingPathComponent("binding.json"), to: root.appendingPathComponent("binding.json"))
        var configuration = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(contentsOf: installed.appendingPathComponent("runtime.json"))) as? [String: Any])
        var setup = try XCTUnwrap(configuration["setup"] as? [String: Any])
        var manifest = try XCTUnwrap(setup["manifest"] as? [String: Any])
        let owner = try XCTUnwrap(manifest["id"] as? String)
        let actionID = String(repeating: "b", count: 32)
        manifest["required_capabilities"] = (manifest["required_capabilities"] as? [String] ?? []) + ["browser.keep"]
        setup["manifest"] = manifest; setup["contract_profile"] = "surface-0.2"
        setup["initial_effect_ids"] = ["actions": [actionID], "timers": [], "llm_requests": []]
        setup["initial_actions"] = [["id": actionID, "coglet": owner, "capability": "browser.keep",
            "args": ["tab_id": 1, "why": "result"], "deadline": 60_000_000, "correlation_id": actionID]]
        let catalogs = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().appendingPathComponent("Resources/Catalogs")
        configuration["trusted_extension_catalog"] = ["json": try String(contentsOf: catalogs.appendingPathComponent("browser.catalog.v1.json"), encoding: .utf8),
            "sha256": BrowserSurfaceProvisioning.catalogPin]
        configuration["setup"] = setup; configuration["wal"] = root.appendingPathComponent("state.wal").path
        try JSONSerialization.data(withJSONObject: configuration, options: [.sortedKeys]).write(to: root.appendingPathComponent("runtime.json"))

        let recorder = FenceRecorder()
        var attached: BrowserSurfaceMailbox?
        var executor: Task<Void, Never>?
        let host = RuntimeHost(directory: root)
        host.automaticallyPolls = false
        addTeardownBlock { @MainActor in executor?.cancel(); await host.stop() }
        host.installBrowserSurface { mailbox in
            attached = mailbox
            mailbox.setHandlers(.init(wake: {}, fence: { recorder.record($0) }))
            // Fake native owner: executes through the mailbox exactly as the App glue must.
            executor = Task.detached {
                while !Task.isCancelled {
                    if let next = mailbox.nextRunnable() {
                        guard next.command.isCurrent else { mailbox.finish(next.command, .cancelled); continue }
                        recorder.didExecute()
                        mailbox.finish(next.command, .succeeded((try? CogletTypes.CBORCodec.encodeProfile(.map([]))) ?? []))
                    } else { try? await Task.sleep(for: .milliseconds(5)) }
                }
            }
        }
        await host.start()
        XCTAssertEqual(host.state, .running, host.errorMessage ?? "")
        XCTAssertNotNil(attached)
        let deadline = Date().addingTimeInterval(10)
        var outcome: CogletTypes.CBORValue?
        repeat {
            await host.poll()
            let ledger = try CogletTypes.CBORCodec.decodeProfile(Array(Data(contentsOf: root.appendingPathComponent("surface/ledger.cbor"))))
            if case .array(let rows)? = ledger["records"]?[owner + "/" + actionID]?["outcome"], let first = rows.first { outcome = first }
            if outcome != nil || host.state != .running { break }
            try await Task.sleep(for: .milliseconds(20))
        } while Date() < deadline
        XCTAssertEqual(outcome?["status"], .text("succeeded"), "browser action must complete via the native mailbox receipt")
        XCTAssertEqual(recorder.count, 1)
        XCTAssertTrue(host.actions.isEmpty, "browser actions must never enter RuntimeAction speech decoding")
        // Host stop is the runtime Kill path: it fences the native owner and ends the task.
        await host.stop()
        XCTAssertTrue(recorder.fences.contains(.stopAll))
        XCTAssertTrue(recorder.fences.contains(.endTask(owner: owner)))
        XCTAssertNil(attached?.nextRunnable())
        XCTAssertThrowsError(try attached?.enqueue(owner: owner, id: "late", operation: "browser.keep", args: [0xa0], taskLabel: nil, epoch: 1, deadline: UInt64.max))
    }
}
