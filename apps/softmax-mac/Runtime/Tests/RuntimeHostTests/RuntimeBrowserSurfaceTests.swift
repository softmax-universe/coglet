import Foundation
import XCTest
import CogletSurface
import CogletTypes
import SoftmaxCore
@testable import SoftmaxRuntime
import SoftmaxBrowser
import SoftmaxBrowserKit
@testable import SoftmaxBrowserRuntime

private struct SchedulerConsent: BrowserConsentPresenting {
    func requestConsent(_ request: BrowserConsentRequest) async -> Bool { false }
    func cancelAll() async {}
}

/// Recording native wire peer; NOT a signed extension or a real Chromium tab.
private final class SchedulerTransport: BrowserBridgeTransport, @unchecked Sendable {
    private let lock = NSLock()
    private var messages: [BrowserJSON] = []
    private var reply: (@Sendable (Data) -> Void)?
    private var holdEnd = true
    var all: [BrowserJSON] { lock.withLock { messages } }
    func connect(_ reply: @escaping @Sendable (Data) -> Void) { lock.withLock { self.reply = reply } }
    func close() {}
    func send(_ data: Data) throws {
        let message = try BrowserJSON.parse(data, maxBytes: BrowserLimits.maxToBrowserMessageBytes)
        let held = lock.withLock {
            messages.append(message)
            return message["operation"]?.stringValue == "task.end" && holdEnd
        }
        if !held { respond(message) }
    }
    func releaseEnd() {
        let message = lock.withLock {
            holdEnd = false
            return messages.last { $0["operation"]?.stringValue == "task.end" }
        }
        if let message { respond(message) }
    }
    private func respond(_ message: BrowserJSON) {
        guard let id = message["id"], let data = try? BrowserJSON.object([
            "id": id, "result": .object([:])
        ]).serialized() else { return }
        lock.withLock { reply }?(data)
    }
}

/// Real cogletd/WAMR -> RuntimeHost -> mailbox -> production native owner/adapter.
/// The final native wire peer is a recording fixture, not a signed browser.
/// The host capability endpoint is the native terminal-event source under test;
/// this does not claim that a remote Factory subscription exists.
final class RuntimeBrowserSurfaceTests: XCTestCase {
    @MainActor func testBrowserCatalogActionFlowsThroughMailboxAndKillFencesNativeOwner() async throws {
        try await exercise()
    }
    @MainActor func testSchedulerStartRejectsSupersededBootLifetime() async throws {
        try await exercise(supersedeAtStartup: true)
    }
    @MainActor func testScheduledInputCannotAcquireSuccessorAuthorityAcrossExecutorHandoff() async throws {
        try await exercise(supersedeAtInput: true)
    }
    @MainActor private func exercise(supersedeAtStartup: Bool = false, supersedeAtInput: Bool = false) async throws {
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
        // The shared installer now produces a Face guest, whose speech.partial,
        // speech.barge_in and action.outcome subscriptions are not operations in
        // this deliberately single-browser catalog session. Provision the exact
        // contract exercised here, not whichever manifest the installer ships.
        manifest["subscriptions"] = ["speech.end"]
        manifest["required_capabilities"] = ["speech.speak_chunk", "browser.keep"]
        setup["manifest"] = manifest; setup["contract_profile"] = "surface-0.2"
        setup["initial_effect_ids"] = ["actions": [actionID], "timers": [], "llm_requests": []]
        setup["initial_actions"] = [["id": actionID, "coglet": owner, "capability": "browser.keep",
            "args": ["tab_id": 1, "why": "result"], "deadline": 60_000_000, "correlation_id": actionID]]
        let catalogs = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().appendingPathComponent("../../spec/catalogs")
        configuration["trusted_extension_catalog"] = ["json": try String(contentsOf: catalogs.appendingPathComponent("browser.catalog.v1.json"), encoding: .utf8),
            "sha256": BrowserSurfaceProvisioning.catalogPin]
        configuration["setup"] = setup; configuration["wal"] = root.appendingPathComponent("state.wal").path
        try JSONSerialization.data(withJSONObject: configuration, options: [.sortedKeys]).write(to: root.appendingPathComponent("runtime.json"))

        let adapter = BrowserBridgeAdapter(policy: { .init() }, consent: SchedulerConsent())
        let transport = SchedulerTransport()
        let connection = await adapter.attach(transport)
        transport.connect { data in Task { await adapter.receive(data, generation: connection) } }
        let native = BrowserSurfaceOwner()
        var attached: BrowserSurfaceMailbox?
        let host = RuntimeHost(directory: root)
        host.automaticallyPolls = false
        addTeardownBlock { @MainActor in transport.releaseEnd(); native.detach(); await host.stop() }
        host.installBrowserSurface { mailbox in
            attached = mailbox
            native.attach(mailbox: mailbox, adapter: adapter)
        }
        if supersedeAtStartup {
            host.afterBootHandoff = { host.openBrowserTurn() }
            do {
                _ = try await host.startBrowserTask(taskID: "scheduler-task", attempt: 3)
                XCTFail("boot supersession must reject issuance, never return a local successor token")
            } catch { /* Exact original lifetime was revoked before issuance. */ }
            XCTAssertEqual(host.state, .running, host.errorMessage ?? "boot must succeed before supersession is tested")
            XCTAssertNil(host.errorMessage)
            XCTAssertEqual(attached?.taskLifetime.schedulerTaskID, "scheduler-task")
            XCTAssertThrowsError(try attached?.admitTaskInput(attached!.taskLifetime))
            return
        }
        let lifetime: BrowserTaskLifetime
        do {
            lifetime = try await host.startBrowserTask(taskID: "scheduler-task", attempt: 3)
        } catch {
            XCTFail("Scheduled browser boot failed: \(host.errorMessage ?? String(describing: error))")
            throw error
        }
        XCTAssertEqual(lifetime.schedulerTaskID, "scheduler-task")
        XCTAssertEqual(lifetime.attempt, 3)
        XCTAssertNotEqual(lifetime.taskID, owner)
        XCTAssertEqual(host.state, .running, host.errorMessage ?? "")
        XCTAssertNotNil(attached)
        let deadline = Date().addingTimeInterval(10)
        var outcome: CogletTypes.CBORValue?
        repeat {
            await host.poll()
            let ledger = try CogletTypes.CBORCodec.decodeProfile(Array(Data(contentsOf: root.appendingPathComponent("surface/ledger.cbor"))))
            if case .text(let encoded)? = ledger["records"]?[owner + "/" + actionID]?["outcome"],
               let receipt = Data(base64Encoded: encoded) {
                outcome = try CogletTypes.CBORCodec.decodeProfile(Array(receipt))
            }
            if outcome != nil || host.state != .running { break }
            try await Task.sleep(for: .milliseconds(20))
        } while Date() < deadline
        XCTAssertEqual(outcome?["status"], .text("succeeded"), "browser action must complete via the native mailbox receipt")
        XCTAssertTrue(host.actions.isEmpty, "browser actions must never enter RuntimeAction speech decoding")
        for message in transport.all where message["operation"] != nil {
            XCTAssertEqual(message["context"]?["task_id"]?.stringValue, lifetime.taskID)
        }
        if supersedeAtInput {
            host.beforeTranscriptHandoff = {
                _ = host.endBrowserTasks(lifetime)
                host.openBrowserTurn()
            }
            try await host.submitBrowserTaskTranscript("stale scheduler text", lifetime: lifetime)
            XCTAssertTrue(attached?.taskLifetime === lifetime, "revoked input must not find a successor token")
            XCTAssertThrowsError(try attached?.enqueue(owner: owner, id: "stale-output", operation: "browser.keep", args: [0xa0], taskLabel: nil, epoch: 1, deadline: UInt64.max))
        }
        XCTAssertEqual(host.endBrowserTasks(lifetime), .pending)
        XCTAssertEqual(host.endBrowserTasks(lifetime), .pending)
        XCTAssertNil(attached?.nextRunnable())
        XCTAssertThrowsError(try attached?.enqueue(owner: owner, id: "late", operation: "browser.keep", args: [0xa0], taskLabel: nil, epoch: 1, deadline: UInt64.max))
        for _ in 0..<300 {
            if transport.all.contains(where: { $0["operation"]?.stringValue == "task.end" }) { break }
            try await Task.sleep(for: .milliseconds(10))
        }
        XCTAssertEqual(transport.all.filter { $0["operation"]?.stringValue == "task.end" }.count, 1)
        XCTAssertEqual(host.endBrowserTasks(lifetime), .pending, "submission is not cleanup acknowledgement")
        transport.releaseEnd()
        for _ in 0..<300 {
            if host.endBrowserTasks(lifetime) == .acknowledged { break }
            try await Task.sleep(for: .milliseconds(10))
        }
        XCTAssertEqual(host.endBrowserTasks(lifetime), .acknowledged)
        XCTAssertEqual(host.state, .running, "automatic terminal cleanup does not require a session stop/new input")
        let foreign = BrowserSurfaceMailbox(schedulerTaskID: "scheduler-task", attempt: 3).taskLifetime
        XCTAssertEqual(host.endBrowserTasks(foreign), .rejected)
        XCTAssertEqual(transport.all.filter { $0["operation"]?.stringValue == "task.end" }.count, 1)
        do {
            _ = try await host.startBrowserTask(taskID: "successor", attempt: 1)
            XCTFail("a live stream cannot be rebound to another scheduler attempt")
        } catch { XCTAssertEqual(host.state, .running) }
        await host.stop()
        XCTAssertEqual(host.endBrowserTasks(lifetime), .rejected)
        let ledgerBefore = try Data(contentsOf: root.appendingPathComponent("surface/ledger.cbor"))
        let walBefore = try Data(contentsOf: root.appendingPathComponent("state.wal"))
        do {
            _ = try await host.startBrowserTask(taskID: "successor", attempt: 1)
            XCTFail("persisted work must not be relabelled with a successor lifetime")
        } catch { /* Explicit fresh provisioning is required; no automatic destructive reset. */ }
        XCTAssertEqual(try Data(contentsOf: root.appendingPathComponent("surface/ledger.cbor")), ledgerBefore)
        XCTAssertEqual(try Data(contentsOf: root.appendingPathComponent("state.wal")), walBefore)
        let replacement = RuntimeHost(directory: root)
        replacement.automaticallyPolls = false
        replacement.installBrowserSurface { _ in }
        await replacement.start()
        XCTAssertEqual(replacement.state, .error, "app reconstruction must not reinterpret a scheduled WAL as a local turn")
        await replacement.stop()
        XCTAssertEqual(try Data(contentsOf: root.appendingPathComponent("state.wal")), walBefore)
    }
}
