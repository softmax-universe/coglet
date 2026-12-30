import XCTest
#if canImport(SoftmaxBrowser)
@testable import SoftmaxBrowser
#endif

@MainActor
final class BrowserUsabilityMonitorTests: XCTestCase {
    private actor Status {
        var enabled = true
        var old = false
        func set(_ enabled: Bool, old: Bool = false) { self.enabled = enabled; self.old = old }
        func read() throws -> Bool {
            if old { throw NSError(domain: "unsupported", code: 1) }
            return enabled
        }
    }
    private func eventually(_ condition: () -> Bool) async throws {
        for _ in 0..<100 {
            if condition() { return }
            try await Task.sleep(for: .milliseconds(10))
        }
        XCTAssertTrue(condition())
    }
    func testOnOffFlipOldDisconnectAndReconnect() async throws {
        let monitor = BrowserUsabilityMonitor()
        let status = Status()
        var shown: String?
        func connect() {
            monitor.start(bundleID: "com.google.Chrome", interval: .milliseconds(10),
                          status: { try await status.read() }) { shown = $0 }
        }
        connect()
        XCTAssertNil(shown, "Unknown until a reply arrives")
        try await eventually { shown != nil }
        await status.set(false)
        try await eventually { shown == nil }
        await status.set(true)
        try await eventually { shown != nil }
        await status.set(true, old: true)
        try await eventually { shown == nil }
        monitor.start(bundleID: nil, status: { true }) { shown = $0 }
        XCTAssertNil(shown)
        await status.set(true)
        connect()
        try await eventually { shown != nil }
        monitor.stop()
    }
    func testLateReplyFromReplacedConnectionCannotRestoreIcon() async throws {
        let monitor = BrowserUsabilityMonitor()
        var reply: CheckedContinuation<Bool, Never>?
        var shown: String?
        monitor.start(bundleID: "old", status: {
            await withCheckedContinuation { continuation in
                Task { @MainActor in reply = continuation }
            }
        }) { shown = $0 }
        try await eventually { reply != nil }
        monitor.start(bundleID: nil, status: { true }) { shown = $0 }
        reply?.resume(returning: true)
        try await Task.sleep(for: .milliseconds(20))
        XCTAssertNil(shown)
    }
}
