import XCTest
import Foundation
import AppKit
import CogletTypes
import SoftmaxCore
#if canImport(SoftmaxBrowserKit)
import SoftmaxBrowserKit
#endif
#if canImport(SoftmaxBrowser)
import SoftmaxBrowser
#endif
#if canImport(SoftmaxBrowserRuntime)
@testable import SoftmaxBrowserRuntime
#endif

private struct LaneConsent: BrowserConsentPresenting {
    func requestConsent(_ request: BrowserConsentRequest) async -> Bool { false }
    func cancelAll() async {}
}

/// A native-wire fixture, not a real extension or authenticated browser.
private final class LaneTransport: BrowserBridgeTransport, @unchecked Sendable {
    private let lock = NSLock()
    private var messages: [BrowserJSON] = []
    private var reply: (@Sendable (Data) -> Void)?
    private var holdEnds = true
    private var failEnd = false
    private var alwaysFailEnd = false
    private var holdFirstBegin = true
    private var holdTabs = false

    func connect(_ reply: @escaping @Sendable (Data) -> Void) { lock.withLock { self.reply = reply } }
    func configure(failEnd: Bool = false, alwaysFailEnd: Bool = false) {
        lock.withLock { self.failEnd = failEnd; self.alwaysFailEnd = alwaysFailEnd }
    }
    func allowInitialBegin() { lock.withLock { holdFirstBegin = false } }
    func delayTabs() { lock.withLock { holdTabs = true } }
    var all: [BrowserJSON] { lock.withLock { messages } }
    var operations: [String] { all.compactMap { $0["operation"]?.stringValue } }
    func close() {}
    func send(_ data: Data) throws {
        let message = try BrowserJSON.parse(data, maxBytes: BrowserLimits.maxToBrowserMessageBytes)
        let decision = lock.withLock { () -> (Bool, Bool) in
            messages.append(message)
            let op = message["operation"]?.stringValue
            if op == "task.begin", holdFirstBegin { holdFirstBegin = false; return (false, false) }
            if op == "browser.tabs", holdTabs { return (false, false) }
            if op == "task.end", failEnd || alwaysFailEnd { failEnd = false; return (true, true) }
            return (op != "task.end" || !holdEnds, false)
        }
        if decision.0 { respond(message, failure: decision.1) }
    }
    func releaseEnd() {
        let pending = lock.withLock { () -> BrowserJSON? in
            holdEnds = false
            return messages.last { $0["operation"]?.stringValue == "task.end" }
        }
        if let pending { respond(pending) }
    }
    private func respond(_ message: BrowserJSON, failure: Bool = false) {
        guard let id = message["id"] else { return }
        let body: BrowserJSON
        if failure { body = .object(["id": id, "error": .object(["code": .string("unavailable"), "message": .string("retry cleanup")])]) }
        else {
            let result: BrowserJSON
            switch message["operation"]?.stringValue {
            case "browser.tabs":
                result = .object(["connected": .bool(true), "browser": .string("Fixture"), "tabs": .array([])])
            case "browser.prepare_commit":
                result = .object(["origin": .string("https://example.com"), "target": .string("Send"),
                                  "action": .string("submit"), "nonce": .string(String(repeating: "a", count: 32)), "nav_seq": .int(1)])
            default: result = .object([:])
            }
            body = .object(["id": id, "result": result])
        }
        if let data = try? body.serialized(), let reply = lock.withLock({ self.reply }) { reply(data) }
    }
}

@MainActor
final class BrowserSurfaceOwnerTests: XCTestCase {
    private func mailbox(readTabs: Bool = false) throws -> BrowserSurfaceMailbox {
        let box = BrowserSurfaceMailbox()
        try box.activate(incarnation: 1, epoch: 7,
            grant: .init(owner: "owner", operations: readTabs ? ["browser.snapshot", "browser.tabs"] : ["browser.snapshot"], expires: UInt64.max))
        return box
    }
    private func enqueue(_ box: BrowserSurfaceMailbox, _ id: String) throws {
        let args = try CBORCodec.encodeProfile(.map([.init("tab_id", .unsigned(1)), .init("max_nodes", .unsigned(32))]))
        try box.enqueue(owner: "owner", id: id, operation: "browser.snapshot", args: args, taskLabel: nil,
                        epoch: 7, deadline: UInt64.max)
    }
    private func eventually(_ description: String, _ predicate: () -> Bool) async {
        for _ in 0..<300 {
            if predicate() { return }
            try? await Task.sleep(for: .milliseconds(10))
        }
        XCTFail(description)
    }
    private func fixture() async -> (BrowserBridgeAdapter, LaneTransport) {
        let adapter = BrowserBridgeAdapter(policy: { .init(allowedOrigins: ["https://example.com"]) }, consent: LaneConsent())
        let transport = LaneTransport()
        let generation = await adapter.attach(transport)
        transport.connect { data in Task { await adapter.receive(data, generation: generation) } }
        return (adapter, transport)
    }

    func testRepeatedNativeBeginsKeepActionsOnFreshOpaqueTaskIdentity() async throws {
        let (adapter, transport) = await fixture()
        transport.allowInitialBegin(); transport.releaseEnd()
        let args: BrowserJSON = .object(["tab_id": .int(1), "max_nodes": .int(32)])
        try await adapter.beginTask(cogletID: "owner", label: nil)
        _ = try await adapter.perform("browser.snapshot", args: args, cogletID: "owner")
        try await adapter.beginTask(cogletID: "owner", label: nil)
        _ = try await adapter.perform("browser.snapshot", args: args, cogletID: "owner")
        let begins = transport.all.filter { $0["operation"]?.stringValue == "task.begin" }
        let actions = transport.all.filter { $0["operation"]?.stringValue == "browser.snapshot" }
        XCTAssertEqual(begins.count, 2); XCTAssertEqual(actions.count, 2)
        let first = try XCTUnwrap(begins.first?["context"]?["task_id"]?.stringValue)
        let last = try XCTUnwrap(begins.last?["context"]?["task_id"]?.stringValue)
        XCTAssertNotEqual(first, "owner"); XCTAssertNotEqual(first, last)
        XCTAssertEqual(actions.first?["context"]?["task_id"]?.stringValue, first)
        XCTAssertEqual(actions.last?["context"]?["task_id"]?.stringValue, last)
    }

    func testEndCancelsBeginAndWaitsForRetriedCleanupBeforeSuccessorBegin() async throws {
        let (adapter, transport) = await fixture()
        transport.configure(failEnd: true)
        let native = BrowserSurfaceOwner(), box = try mailbox()
        native.attach(mailbox: box, adapter: adapter)
        defer { native.detach() }
        try enqueue(box, "old")
        await eventually("first begin dispatched") { transport.operations.contains("task.begin") }
        box.openTurn()
        try enqueue(box, "successor")
        await eventually("failed cleanup retried") { transport.operations.filter { $0 == "task.end" }.count == 2 }
        XCTAssertEqual(transport.operations.filter { $0 == "task.begin" }.count, 1)
        XCTAssertFalse(transport.operations.contains("browser.snapshot"), "revoked begin never dispatches its effect")
        transport.releaseEnd()
        await eventually("successor dispatched only after cleanup ack") { transport.operations.contains("browser.snapshot") }
        XCTAssertEqual(transport.operations.filter { $0 == "task.begin" }.count, 2)
        let ops = transport.operations
        XCTAssertLessThan(try XCTUnwrap(ops.lastIndex(of: "task.end")), try XCTUnwrap(ops.lastIndex(of: "task.begin")))
    }

    func testReplacementMailboxDoesNotReceiveOldKillOrBeginBeforeOldCleanup() async throws {
        let (adapter, transport) = await fixture()
        let native = BrowserSurfaceOwner(), old = try mailbox(), successor = try mailbox()
        native.attach(mailbox: old, adapter: adapter)
        defer { native.detach() }
        try enqueue(old, "old")
        await eventually("old begin dispatched") { transport.operations.contains("task.begin") }
        native.attach(mailbox: successor, adapter: adapter)
        try enqueue(successor, "new")
        await eventually("old cleanup dispatched") { transport.operations.contains("task.end") }
        XCTAssertEqual(transport.operations.filter { $0 == "task.begin" }.count, 1)
        transport.releaseEnd()
        await eventually("new effect dispatched") { transport.operations.contains("browser.snapshot") }
        XCTAssertFalse(successor.isControlClosed, "old incarnation Kill cannot close successor control")
    }

    func testNavigationIsBoundToExactMailboxWhileToolbarStopReachesSuccessor() async throws {
        let adapter = BrowserBridgeAdapter(policy: { .init() }, consent: LaneConsent())
        let transport = LaneTransport()
        transport.allowInitialBegin(); transport.releaseEnd()
        let generation = await adapter.attach(transport)
        transport.connect { data in Task.detached { await adapter.receive(data, generation: generation) } }
        let native = BrowserSurfaceOwner(), old = try mailbox(), successor = try mailbox()
        native.attach(mailbox: old, adapter: adapter)
        defer { native.detach() }
        try enqueue(old, "old")
        await eventually("old action completed") { !old.drainReceipts().isEmpty }
        let oldScope = try XCTUnwrap(transport.all.first { $0["operation"]?.stringValue == "task.begin" }?["context"]?["observation_scope"]?.stringValue)
        func navigate(_ scope: String) async throws {
            let event: BrowserJSON = .object(["type": .string("event"), "operation": .string("browser.navigated"),
                "observation_scope": .string(scope), "payload": .object([
                    "tab_id": .int(1), "nav_seq": .int(2), "url": .string("https://example.com/")])])
            await adapter.receive(try event.serialized(), generation: generation)
        }
        try await navigate(oldScope)
        XCTAssertEqual(old.drainEvents().map(\.operation), ["browser.navigated"])
        native.attach(mailbox: successor, adapter: adapter)
        try await navigate(oldScope)
        XCTAssertTrue(successor.drainEvents().isEmpty)
        try enqueue(successor, "new")
        await eventually("successor action completed") { !successor.drainReceipts().isEmpty }
        let newScope = try XCTUnwrap(transport.all.last { $0["operation"]?.stringValue == "task.begin" }?["context"]?["observation_scope"]?.stringValue)
        XCTAssertNotEqual(oldScope, newScope)
        try await navigate(oldScope)
        XCTAssertTrue(successor.drainEvents().isEmpty)
        try await navigate(newScope)
        XCTAssertEqual(successor.drainEvents().map(\.operation), ["browser.navigated"])
        await adapter.kill(reason: "user_toolbar_stop", notifyExtension: false)
        XCTAssertTrue(successor.isControlClosed)
    }

    func testNavigationScopeRotatesAcrossTurnsOfTheSameMailbox() async throws {
        let adapter = BrowserBridgeAdapter(policy: { .init() }, consent: LaneConsent())
        let transport = LaneTransport()
        transport.allowInitialBegin()
        let generation = await adapter.attach(transport)
        transport.connect { data in Task.detached { await adapter.receive(data, generation: generation) } }
        let native = BrowserSurfaceOwner(), box = try mailbox()
        native.attach(mailbox: box, adapter: adapter)
        defer { native.detach() }
        try enqueue(box, "first-turn")
        await eventually("first action completed") { !box.drainReceipts().isEmpty }
        let oldScope = try XCTUnwrap(transport.all.first { $0["operation"]?.stringValue == "task.begin" }?["context"]?["observation_scope"]?.stringValue)
        func navigate(_ scope: String) async throws {
            let event: BrowserJSON = .object(["type": .string("event"), "operation": .string("browser.navigated"),
                "observation_scope": .string(scope), "payload": .object([
                    "tab_id": .int(1), "nav_seq": .int(2), "url": .string("https://example.com/")])])
            await adapter.receive(try event.serialized(), generation: generation)
        }
        try await navigate(oldScope)
        // An already queued old-turn event must not cross the boundary either.
        box.openTurn()
        XCTAssertTrue(box.drainEvents().isEmpty)
        try await navigate(oldScope)
        XCTAssertTrue(box.drainEvents().isEmpty, "old navigation is fenced before native cleanup finishes")
        try enqueue(box, "second-turn")
        await eventually("old cleanup dispatched") { transport.operations.contains("task.end") }
        transport.releaseEnd()
        await eventually("second action completed") {
            box.drainReceipts().contains { $0.id == "second-turn" }
        }
        let newScope = try XCTUnwrap(transport.all.last { $0["operation"]?.stringValue == "task.begin" }?["context"]?["observation_scope"]?.stringValue)
        XCTAssertNotEqual(oldScope, newScope, "a mailbox is not an observation turn")
        try await navigate(oldScope)
        XCTAssertTrue(box.drainEvents().isEmpty)
        try await navigate(newScope)
        XCTAssertEqual(box.drainEvents().map(\.operation), ["browser.navigated"])
        await adapter.kill(reason: "user_toolbar_stop", notifyExtension: false)
        XCTAssertTrue(box.isControlClosed, "toolbar Stop stays global across scope rotation")
    }

    func testTaskEndArmsFreshWaitingScopeAndSameTurnBeginRotatesItAgain() async throws {
        let adapter = BrowserBridgeAdapter(policy: { .init(allowedOrigins: ["https://example.com"]) }, consent: LaneConsent())
        let transport = LaneTransport()
        transport.allowInitialBegin(); transport.releaseEnd()
        let generation = await adapter.attach(transport)
        transport.connect { data in Task.detached { await adapter.receive(data, generation: generation) } }
        let native = BrowserSurfaceOwner(), box = try mailbox()
        native.attach(mailbox: box, adapter: adapter)
        defer { native.detach() }
        try enqueue(box, "execution")
        await eventually("first effect completed") { !box.drainReceipts().isEmpty }
        let execution = try XCTUnwrap(transport.all.first { $0["operation"]?.stringValue == "task.begin" }?["context"]?["observation_scope"]?.stringValue)
        box.endTasks()
        await eventually("task.end carries waiting scope") { transport.operations.contains("task.end") }
        let ending = try XCTUnwrap(transport.all.first { $0["operation"]?.stringValue == "task.end" })
        let waiting = try XCTUnwrap(ending["context"]?["observation_scope"]?.stringValue)
        XCTAssertNotEqual(execution, waiting)
        XCTAssertEqual(ending["context"]?["allowed_origins"], .array([.string("https://example.com")]))
        func navigate(_ scope: String) async throws {
            let event: BrowserJSON = .object(["type": .string("event"), "operation": .string("browser.navigated"),
                "observation_scope": .string(scope), "payload": .object([
                    "tab_id": .int(1), "nav_seq": .int(2), "url": .string("https://example.com/signed-in")])])
            await adapter.receive(try event.serialized(), generation: generation)
        }
        try await navigate(execution)
        XCTAssertTrue(box.drainEvents().isEmpty)
        try await navigate(waiting)
        XCTAssertEqual(box.drainEvents().map(\.operation), ["browser.navigated"], "waiting observation survives execution task end")
        box.openTurn() // A new host attempt, never a guest resurrection of the terminal task.
        let sameTurn = box.turnGeneration
        try enqueue(box, "resume")
        await eventually("resumed effect completed") { box.drainReceipts().contains { $0.id == "resume" } }
        XCTAssertEqual(box.turnGeneration, sameTurn)
        let resumed = try XCTUnwrap(transport.all.last { $0["operation"]?.stringValue == "task.begin" }?["context"]?["observation_scope"]?.stringValue)
        XCTAssertNotEqual(waiting, resumed)
        try await navigate(waiting)
        XCTAssertTrue(box.drainEvents().isEmpty)
        try await navigate(resumed)
        XCTAssertEqual(box.drainEvents().map(\.operation), ["browser.navigated"])
    }

    func testCleanupAfterToolbarStopNeverArmsWaitingScope() async throws {
        let adapter = BrowserBridgeAdapter(policy: { .init() }, consent: LaneConsent())
        let transport = LaneTransport()
        transport.allowInitialBegin(); transport.releaseEnd()
        let generation = await adapter.attach(transport)
        transport.connect { data in Task.detached { await adapter.receive(data, generation: generation) } }
        let native = BrowserSurfaceOwner(), box = try mailbox()
        native.attach(mailbox: box, adapter: adapter)
        defer { native.detach() }
        try enqueue(box, "before-stop")
        await eventually("effect completed") { !box.drainReceipts().isEmpty }
        await adapter.kill(reason: "user_toolbar_stop", notifyExtension: false)
        XCTAssertTrue(box.isControlClosed)
        box.endTasks()
        await eventually("cleanup dispatched") { transport.operations.contains("task.end") }
        let ending = try XCTUnwrap(transport.all.first { $0["operation"]?.stringValue == "task.end" })
        XCTAssertNil(ending["context"]?["observation_scope"], "cleanup after Stop only releases tabs")
    }

    func testRevokedOrdinaryActionDoesNotReachTransport() async throws {
        let (adapter, transport) = await fixture()
        do {
            _ = try await adapter.perform("browser.snapshot", args: .object(["tab_id": .int(1), "max_nodes": .int(32)]),
                                          cogletID: "owner", authorized: { false })
            XCTFail("revoked action should fail")
        } catch let error as BrowserBridgeError { XCTAssertEqual(error.code, "cancelled") }
        XCTAssertTrue(transport.all.isEmpty)
    }

    func testToolbarStopDuringOldCleanupClosesSuccessorImmediately() async throws {
        let (adapter, transport) = await fixture()
        let native = BrowserSurfaceOwner(), old = try mailbox(), successor = try mailbox()
        native.attach(mailbox: old, adapter: adapter)
        defer { native.detach() }
        try enqueue(old, "old")
        await eventually("old begin dispatched") { transport.operations.contains("task.begin") }
        native.attach(mailbox: successor, adapter: adapter)
        try enqueue(successor, "new")
        await eventually("old cleanup pending") { transport.operations.contains("task.end") }
        await adapter.kill(reason: "user_toolbar_stop", notifyExtension: false)
        XCTAssertTrue(successor.isControlClosed, "Stop must route synchronously, not wait behind cleanup")
        transport.releaseEnd()
        try? await Task.sleep(for: .milliseconds(100))
        XCTAssertFalse(transport.operations.contains("browser.snapshot"))
    }

    func testPermanentCleanupFailureIsBoundedAndNeverResumesOldTask() async throws {
        let (adapter, transport) = await fixture()
        transport.configure(alwaysFailEnd: true)
        let native = BrowserSurfaceOwner(), old = try mailbox()
        native.attach(mailbox: old, adapter: adapter)
        defer { native.detach() }
        try enqueue(old, "old")
        await eventually("old begin dispatched") { transport.operations.contains("task.begin") }
        old.endTasks()
        await eventually("cleanup attempted twice") { transport.operations.filter { $0 == "task.end" }.count == 2 }
        try? await Task.sleep(for: .milliseconds(300))
        XCTAssertEqual(transport.operations.filter { $0 == "task.end" }.count, 2, "no infinite retry loop")
        XCTAssertThrowsError(try enqueue(old, "retired"))
        let successor = try mailbox()
        native.attach(mailbox: successor, adapter: adapter)
        try enqueue(successor, "blocked")
        await eventually("successor retries retained cleanup instead of begin") { transport.operations.filter { $0 == "task.end" }.count >= 3 }
        XCTAssertEqual(transport.operations.filter { $0 == "task.begin" }.count, 1)
        XCTAssertFalse(transport.operations.contains("browser.snapshot"))
        transport.configure()
        transport.releaseEnd()
        let recovered = try mailbox()
        native.attach(mailbox: recovered, adapter: adapter)
        try enqueue(recovered, "recovered")
        await eventually("shared lane recovers after cleanup becomes possible") { transport.operations.contains("browser.snapshot") }
        XCTAssertEqual(transport.operations.filter { $0 == "task.begin" }.count, 2)
    }

    func testTaskEndDismissesRealNativeConsentAndNeverDispatchesCommit() async throws {
        _ = NSApplication.shared
        let adapter = BrowserBridgeAdapter(policy: { .init(allowedOrigins: ["https://example.com"]) },
                                           consent: NativeBrowserConsentPresenter())
        let transport = LaneTransport()
        transport.allowInitialBegin()
        let generation = await adapter.attach(transport)
        transport.connect { data in Task { await adapter.receive(data, generation: generation) } }
        let box = BrowserSurfaceMailbox()
        try box.activate(incarnation: 1, epoch: 7,
                         grant: .init(owner: "owner", operations: ["browser.commit"], expires: UInt64.max))
        let native = BrowserSurfaceOwner()
        native.attach(mailbox: box, adapter: adapter)
        defer { transport.releaseEnd(); native.detach() }
        let args = try CBORCodec.encodeProfile(.map([
            .init("tab_id", .unsigned(1)), .init("nav_seq", .unsigned(1)),
            .init("step", .map([.init("kind", .text("submit")), .init("ref", .text("e1"))])),
            .init("summary", .text("Send fixture"))]))
        try box.enqueue(owner: "owner", id: "commit", operation: "browser.commit", args: args,
                        taskLabel: nil, epoch: 7, deadline: UInt64.max)
        func consentVisible() -> Bool {
            NSApp.windows.contains { $0.identifier?.rawValue == "softmax.browser.consent" && $0.isVisible }
        }
        await eventually("real modeless consent visible") { consentVisible() }
        box.endTasks()
        await eventually("task-end dismisses native card without answering") { !consentVisible() }
        await eventually("cleanup starts after cancelled consent returns") { transport.operations.contains("task.end") }
        XCTAssertFalse(transport.operations.contains("browser.commit"))
    }

    func testCleanupTimeoutDoesNotEmitDelayedStopIntoSuccessor() async throws {
        let adapter = BrowserBridgeAdapter(policy: { .init() }, consent: LaneConsent(), requestTimeoutNs: 50_000_000)
        let transport = LaneTransport()
        let generation = await adapter.attach(transport)
        transport.connect { data in Task.detached { await adapter.receive(data, generation: generation) } }
        // Exercise cleanup deadlines, not a race between a 50 ms begin
        // deadline and XCTest/MainActor polling during other native UI tests.
        // Finish the first action before replacing its mailbox; held task.end
        // replies below still run through the real adapter timeout path.
        transport.allowInitialBegin()
        let native = BrowserSurfaceOwner(), old = try mailbox(), successor = try mailbox()
        native.attach(mailbox: old, adapter: adapter)
        defer { transport.releaseEnd(); native.detach() }
        try enqueue(old, "old")
        await eventually("old action completed before replacement") { !old.drainReceipts().isEmpty }
        native.attach(mailbox: successor, adapter: adapter)
        successor.openTurn()
        await eventually("bounded cleanup reached second attempt") { transport.operations.filter { $0 == "task.end" }.count == 2 }
        try? await Task.sleep(for: .milliseconds(100))
        XCTAssertFalse(successor.isControlClosed)
        XCTAssertTrue(successor.drainEvents().isEmpty, "internal cleanup timeout is not a person/connection Stop")
    }

    func testInitialTabsCachePrimesWithoutBeginOrPhysicalControl() async throws {
        let (adapter, transport) = await fixture()
        let native = BrowserSurfaceOwner(), box = try mailbox(readTabs: true)
        native.attach(mailbox: box, adapter: adapter)
        defer { native.detach() }
        await eventually("initial fixed read reaches extension") { transport.operations.contains("browser.tabs") }
        await eventually("read cache becomes available") { (try? box.readTabs(owner: "owner")) != nil }
        XCTAssertEqual(transport.operations, ["browser.tabs"], "no task.begin, tabs creation or control resume")
        XCTAssertNil(box.nextRunnable())
    }

    func testMissingReadGrantNeverSendsUnsolicitedTabsRequest() async throws {
        let (adapter, transport) = await fixture()
        transport.allowInitialBegin()
        let native = BrowserSurfaceOwner(), box = try mailbox()
        native.attach(mailbox: box, adapter: adapter)
        defer { transport.releaseEnd(); native.detach() }
        try enqueue(box, "effect")
        await eventually("action completes") { transport.operations.contains("browser.snapshot") }
        try? await Task.sleep(for: .milliseconds(100))
        XCTAssertFalse(transport.operations.contains("browser.tabs"))
        XCTAssertThrowsError(try box.readTabs(owner: "owner"))
    }

    func testActionReceiptDoesNotWaitForOptionalTabsRefreshOrStopOnItsTimeout() async throws {
        let adapter = BrowserBridgeAdapter(policy: { .init() }, consent: LaneConsent(), requestTimeoutNs: 100_000_000)
        let transport = LaneTransport()
        transport.allowInitialBegin()
        let generation = await adapter.attach(transport)
        transport.connect { data in Task { await adapter.receive(data, generation: generation) } }
        let native = BrowserSurfaceOwner(), box = try mailbox(readTabs: true)
        native.attach(mailbox: box, adapter: adapter)
        defer { transport.releaseEnd(); native.detach() }
        await eventually("initial cache primed") { (try? box.readTabs(owner: "owner")) != nil }
        transport.delayTabs()
        try enqueue(box, "effect")
        await eventually("optional refresh dispatched after effect invalidates cache") {
            transport.operations.filter { $0 == "browser.tabs" }.count == 2
        }
        XCTAssertEqual(box.drainReceipts().map(\.id), ["effect"], "receipt precedes optional read response/timeout")
        try? await Task.sleep(for: .milliseconds(150))
        XCTAssertFalse(box.isControlClosed)
        XCTAssertTrue(box.drainEvents().isEmpty)
        XCTAssertFalse(transport.all.contains { $0["type"]?.stringValue == "kill" })
    }
}
