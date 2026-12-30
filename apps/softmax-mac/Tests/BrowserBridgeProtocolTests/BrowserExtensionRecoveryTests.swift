import XCTest
import AppKit
#if canImport(SoftmaxBrowser)
import SoftmaxBrowser
#endif
#if canImport(SoftmaxBrowserKit)
import SoftmaxBrowserKit
#endif

@MainActor
final class BrowserExtensionRecoveryTests: XCTestCase {
    private final class Peer: BrowserBridgeTransport, @unchecked Sendable {
        var deliver: (@Sendable (Data) async -> Void)?
        let lock = NSLock()
        var operations: [String] = []
        var supported = true
        var holdStatus = false
        var holdEnable = false
        var heldEnableReply: Data?
        func send(_ data: Data) throws {
            let request = try BrowserJSON.parse(data, maxBytes: 4096)
            guard let id = request["id"], let operation = request["operation"]?.stringValue else { return }
            lock.withLock { operations.append(operation) }
            if holdStatus && operation == "extension.status" { return }
            if operation == "extension.enable" {
                XCTAssertEqual(request["args"], .object(["user_gesture": .bool(true)]))
            }
            let reply = try BrowserJSON.object(["id": id, "result": .object([
                "enabled": .bool(operation == "extension.enable"), "can_enable": .bool(supported)
            ])]).serialized()
            if operation == "extension.enable" && holdEnable {
                lock.withLock { heldEnableReply = reply }
                return
            }
            Task { await deliver?(reply) }
        }
        func close() {}
        var log: [String] { lock.withLock { operations } }
    }
    private struct Consent: BrowserConsentPresenting {
        let approve: Bool
        func requestConsent(_ request: BrowserConsentRequest) async -> Bool { approve }
        func cancelAll() async {}
    }
    private func rig(approve: Bool = true, timeoutNs: UInt64 = BrowserBridgeAdapter.requestTimeoutNs) async -> (BrowserBridgeAdapter, Peer, UInt64) {
        _ = NSApplication.shared
        let peer = Peer()
        let adapter = BrowserBridgeAdapter(policy: { BrowserPolicySnapshot() }, consent: Consent(approve: approve), requestTimeoutNs: timeoutNs)
        let generation = await adapter.attach(peer)
        peer.deliver = { await adapter.receive($0, generation: generation) }
        return (adapter, peer, generation)
    }
    private func card(_ id: String = "extension_off") -> NSWindow? {
        NSApp.windows.first { $0.isVisible && $0.identifier?.rawValue == "softmax.blocked.\(id)" }
    }
    private func buttons(_ view: NSView) -> [NSButton] {
        (view as? NSButton).map { [$0] } ?? view.subviews.flatMap(buttons)
    }
    private func waitForCard(_ id: String = "extension_off") async throws -> NSWindow {
        for _ in 0..<100 where card(id) == nil { try await Task.sleep(for: .milliseconds(10)) }
        return try XCTUnwrap(card(id))
    }
    func testSupportedClickEnablesAndContinuesOnlyFreshRequest() async throws {
        let (adapter, peer, _) = await rig()
        let recovery = BrowserExtensionRecovery(notices: BlockedNoticePresenter())
        defer { recovery.dismiss() }
        var requests: [String] = []
        recovery.show(adapter: adapter, turn: "old", request: "find a page") { requests.append($0) }
        let window = try await waitForCard()
        XCTAssertEqual(peer.log, ["extension.status"])
        let button = try XCTUnwrap(buttons(try XCTUnwrap(window.contentView)).first { $0.title == "Turn on and continue" })
        XCTAssertEqual(button.keyEquivalent, "")
        button.performClick(nil)
        for _ in 0..<100 where requests.isEmpty { try await Task.sleep(for: .milliseconds(10)) }
        XCTAssertEqual(requests, ["find a page"])
        XCTAssertEqual(peer.log, ["extension.status", "extension.status", "extension.enable"])
        XCTAssertNil(card())
        await adapter.shutdown()
    }
    func testUnsupportedShowsOnlyManualOK() async throws {
        let (adapter, peer, _) = await rig()
        peer.supported = false
        let recovery = BrowserExtensionRecovery(notices: BlockedNoticePresenter())
        defer { recovery.dismiss() }
        recovery.show(adapter: adapter, turn: "old", request: "find a page") { _ in XCTFail("no continuation") }
        let window = try await waitForCard()
        XCTAssertEqual(buttons(try XCTUnwrap(window.contentView)).filter { !$0.title.isEmpty }.map(\.title), ["OK"])
        XCTAssertEqual(peer.log, ["extension.status"])
        await adapter.shutdown()
    }
    func testRefusedConsentNeverEnablesOrContinues() async throws {
        let (adapter, peer, _) = await rig(approve: false)
        let recovery = BrowserExtensionRecovery(notices: BlockedNoticePresenter())
        defer { recovery.dismiss() }
        recovery.show(adapter: adapter, turn: "old", request: "find a page") { _ in XCTFail("no continuation") }
        let window = try await waitForCard()
        try XCTUnwrap(buttons(try XCTUnwrap(window.contentView)).first { $0.title == "Turn on and continue" }).performClick(nil)
        _ = try await waitForCard("extension_enable_failed")
        XCTAssertEqual(peer.log, ["extension.status", "extension.status"])
        await adapter.shutdown()
    }
    func testLostEnableReplyShowsManualRecoveryWithoutRetryOrContinuation() async throws {
        for end in ["stop", "disconnect"] {
            let (adapter, peer, connection) = await rig(timeoutNs: 100_000_000)
            peer.holdEnable = true
            let recovery = BrowserExtensionRecovery(notices: BlockedNoticePresenter())
            defer { recovery.dismiss() }
            var requests: [String] = []
            recovery.show(adapter: adapter, turn: "old", request: "find a page") { requests.append($0) }
            let window = try await waitForCard()
            try XCTUnwrap(buttons(try XCTUnwrap(window.contentView)).first { $0.title == "Turn on and continue" }).performClick(nil)
            _ = try await waitForCard("extension_enable_failed")
            // Let deadline cleanup finish, then deliver the successful but now stale reply.
            try await Task.sleep(for: .milliseconds(150))
            let reply = try XCTUnwrap(peer.lock.withLock { peer.heldEnableReply })
            await adapter.receive(reply, generation: connection)
            try await Task.sleep(for: .milliseconds(30))
            let failure = try XCTUnwrap(card("extension_enable_failed"))
            XCTAssertTrue(failure.isVisible)
            XCTAssertEqual(buttons(try XCTUnwrap(failure.contentView)).filter { !$0.title.isEmpty }.map(\.title), ["OK"])
            XCTAssertEqual(peer.log, ["extension.status", "extension.status", "extension.enable"])
            XCTAssertTrue(requests.isEmpty)
            if end == "stop" { await adapter.kill(reason: "user_toolbar_stop", notifyExtension: false) }
            else { await adapter.transportClosed(generation: connection) }
            XCTAssertNil(card("extension_enable_failed"))
            await adapter.shutdown()
        }
    }
    func testStopAndDisconnectDuringEnableDoNotShowTimeoutRecovery() async throws {
        for end in ["stop", "disconnect", "cancel"] {
            let (adapter, peer, connection) = await rig(timeoutNs: 100_000_000)
            peer.holdEnable = true
            let recovery = BrowserExtensionRecovery(notices: BlockedNoticePresenter())
            defer { recovery.dismiss() }
            recovery.show(adapter: adapter, turn: "old", request: "find a page") { _ in XCTFail("no continuation") }
            let window = try await waitForCard()
            try XCTUnwrap(buttons(try XCTUnwrap(window.contentView)).first { $0.title == "Turn on and continue" }).performClick(nil)
            for _ in 0..<100 where !peer.log.contains("extension.enable") { try await Task.sleep(for: .milliseconds(1)) }
            XCTAssertTrue(peer.log.contains("extension.enable"))
            if end == "stop" { await adapter.kill(reason: "user_toolbar_stop", notifyExtension: false) }
            else if end == "disconnect" { await adapter.transportClosed(generation: connection) }
            else { recovery.dismiss() }
            try await Task.sleep(for: .milliseconds(150))
            let reply = try XCTUnwrap(peer.lock.withLock { peer.heldEnableReply })
            await adapter.receive(reply, generation: connection)
            try await Task.sleep(for: .milliseconds(30))
            XCTAssertNil(card())
            XCTAssertNil(card("extension_enable_failed"))
            XCTAssertEqual(peer.log.filter { $0 == "extension.enable" }.count, 1)
            await adapter.shutdown()
        }
    }
    func testCancelStopAndDisconnectDismissAndFenceLateProbe() async throws {
        for event in ["cancel", "stop", "disconnect"] {
            let (adapter, peer, connection) = await rig()
            peer.holdStatus = event == "cancel"
            let recovery = BrowserExtensionRecovery(notices: BlockedNoticePresenter())
            recovery.show(adapter: adapter, turn: "old", request: "find a page") { _ in XCTFail("no continuation") }
            for _ in 0..<100 where peer.log.isEmpty { try await Task.sleep(for: .milliseconds(10)) }
            if event != "cancel" { _ = try await waitForCard() }
            if event == "cancel" { recovery.dismiss() }
            else if event == "stop" { await adapter.kill(reason: "user_toolbar_stop", notifyExtension: false) }
            else { await adapter.transportClosed(generation: connection) }
            try await Task.sleep(for: .milliseconds(30))
            XCTAssertNil(card())
            XCTAssertFalse(peer.log.contains("extension.enable"))
            recovery.dismiss()
            await adapter.shutdown()
        }
    }
}
