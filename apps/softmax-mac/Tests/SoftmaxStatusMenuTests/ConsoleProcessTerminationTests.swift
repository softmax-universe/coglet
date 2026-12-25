import WebKit
import XCTest
@testable import Softmax

/// Kills the real WebContent process of an open Console: the page is loaded again once per
/// `show()`, so a process that keeps dying cannot loop.
@MainActor
final class ConsoleProcessTerminationTests: XCTestCase {
    func testDeadContentProcessIsReloadedOncePerShow() async throws {
        let controller = ConsoleWindowController(model: ShellModel(testing: true), onVisibilityChanged: {})
        controller.show()
        defer { controller.window?.close() }
        let webView = try XCTUnwrap(controller.window?.contentView as? WKWebView)
        try await waitForLivePage(controller, webView, "first load")

        try await killContentProcess(webView)
        try await waitForLivePage(controller, webView, "reload after the first death")

        // A second death before the next show() resets the state and loads nothing.
        try await killContentProcess(webView)
        try await waitUntil("state reset") { !controller.isPageReady && controller.lastPushed == nil }
        try await Task.sleep(for: .seconds(3))
        XCTAssertFalse(controller.isPageReady, "reloaded more than once per show()")

        controller.window?.close()
        controller.show()
        try await waitForLivePage(controller, webView, "reload when shown again")
    }

    private func killContentProcess(_ webView: WKWebView) async throws {
        // WebKit SPI, used by this test only: the app has no way to reach its content process.
        let pid = try XCTUnwrap(webView.value(forKey: "_webProcessIdentifier") as? pid_t)
        XCTAssertGreaterThan(pid, 0)
        XCTAssertEqual(kill(pid, SIGKILL), 0)
        try await waitUntil("process \(pid) gone") {
            webView.value(forKey: "_webProcessIdentifier") as? pid_t != pid
        }
    }

    /// Ready, holding a pushed snapshot, and answering from the page itself.
    private func waitForLivePage(_ controller: ConsoleWindowController, _ webView: WKWebView,
                                 _ what: String) async throws {
        try await waitUntil(what) {
            guard controller.isPageReady, controller.lastPushed != nil else { return false }
            let kind = try? await webView.evaluateJavaScript("typeof window.__softmaxConsoleUpdate")
            return kind as? String == "function"
        }
    }

    private struct TimedOut: Error { let what: String }

    private func waitUntil(_ what: String, _ condition: () async -> Bool) async throws {
        let deadline = ContinuousClock.now + .seconds(20)
        while await !condition() {
            guard ContinuousClock.now < deadline else { throw TimedOut(what: what) }
            try await Task.sleep(for: .milliseconds(100))
        }
    }
}
