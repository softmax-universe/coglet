#if os(macOS)
import XCTest
import AppKit
@testable import MCPHostCore

final class NativeConfirmationTests: MCPHostTestCase {
    final class ResultBox: @unchecked Sendable {
        private let lock = NSLock()
        private var result: Bool?
        func finish(_ value: Bool) { lock.lock(); result = value; lock.unlock() }
        var value: Bool? { lock.lock(); defer { lock.unlock() }; return result }
    }
    @MainActor private func pump(until predicate: () -> Bool) -> Bool {
        let app = NSApplication.shared
        let end = Date(timeIntervalSinceNow: 3)
        while !predicate() && Date() < end {
            _ = RunLoop.main.run(mode: .default, before: Date(timeIntervalSinceNow: 0.01))
            for _ in 0..<32 {
                guard let event = app.nextEvent(matching: .any, until: Date(), inMode: .default, dequeue: true) else { break }
                app.sendEvent(event)
            }
            app.updateWindows()
        }
        return predicate()
    }
    private func request(_ confirmation: MCPNativeConfirmation, token: MCPCancellationToken) -> ResultBox {
        let result = ResultBox()
        let consent = MCPConsent(server: "native-proof-no-backend", account: "test-only", tool: "NO_EXTERNAL_TOOL",
            summary: "Test fixture: no server or external effect", argumentPreview: "{}")
        DispatchQueue.global().async {
            result.finish((try? confirmation.request(consent, timeout: 5, token: token)) ?? false)
        }
        return result
    }
    @MainActor func testNativeWindowRevocationDismissesAndReleasesWaitingWorker() {
        _ = NSApplication.shared
        let confirmation = MCPNativeConfirmation(), token = MCPCancellationToken()
        defer { confirmation.stop(); confirmation.closeWindows() }
        let result = request(confirmation, token: token)
        XCTAssertTrue(pump { confirmation.visiblePromptCount == 1 })
        XCTAssertNil(result.value) // No native approval => no dispatch authority.
        token.revoke()
        XCTAssertTrue(pump { result.value != nil && confirmation.visiblePromptCount == 0 })
        XCTAssertEqual(result.value, false)
    }
    @MainActor func testNativeStopDeniesVisiblePromptAndFutureRequests() {
        _ = NSApplication.shared
        let confirmation = MCPNativeConfirmation()
        defer { confirmation.stop(); confirmation.closeWindows() }
        let first = request(confirmation, token: MCPCancellationToken())
        XCTAssertTrue(pump { confirmation.visiblePromptCount == 1 })
        confirmation.stop()
        XCTAssertTrue(pump { first.value != nil && confirmation.visiblePromptCount == 0 })
        XCTAssertEqual(first.value, false)
        let second = request(confirmation, token: MCPCancellationToken())
        XCTAssertTrue(pump { second.value != nil })
        XCTAssertEqual(second.value, false)
        XCTAssertEqual(confirmation.visiblePromptCount, 0)
    }
    @MainActor func testRevokedBeforeMainQueueAdmissionNeverShowsPrompt() {
        _ = NSApplication.shared
        let confirmation = MCPNativeConfirmation(), token = MCPCancellationToken()
        defer { confirmation.stop(); confirmation.closeWindows() }
        token.revoke()
        let result = request(confirmation, token: token)
        XCTAssertTrue(pump { result.value != nil })
        XCTAssertEqual(result.value, false)
        XCTAssertEqual(confirmation.visiblePromptCount, 0)
    }
}
#endif
