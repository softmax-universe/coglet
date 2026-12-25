import AppKit
import WebKit
import XCTest
@testable import Softmax

/// Minimizes the real Console window and hides the app: what changed meanwhile reaches the page as
/// soon as the window is back.
@MainActor
final class ConsoleReturnTests: XCTestCase {
    func testWindowThatComesBackGetsTheCurrentStateOnce() async throws {
        let app = NSApplication.shared
        let policy = app.activationPolicy()
        app.setActivationPolicy(.regular) // only such an app can be hidden and minimize to the Dock
        defer { app.setActivationPolicy(policy) }
        let model = ShellModel(testing: true)
        let controller = ConsoleWindowController(model: model, onVisibilityChanged: {})
        controller.show()
        defer {
            app.unhideWithoutActivation()
            controller.window?.close()
        }
        let window = try XCTUnwrap(controller.window)
        let webView = try XCTUnwrap(window.contentView as? WKWebView)
        try await waitUntil("first snapshot") {
            guard controller.isPageReady, controller.lastPushed != nil else { return false }
            let kind = try? await webView.evaluateJavaScript("typeof window.__softmaxConsoleUpdate")
            return kind as? String == "function"
        }
        try await Task.sleep(for: .seconds(1)) // changes made by opening are sent by now
        // Counts what reaches the page from here on.
        _ = try await webView.evaluateJavaScript("""
            { const update = window.__softmaxConsoleUpdate; window.pushes = 0;
              window.__softmaxConsoleUpdate = (...args) => { window.pushes += 1; update(...args); }; } true
            """)

        try await expectCurrentState(controller, webView, model, "minimized",
                                     leave: { window.miniaturize(nil) }, comeBack: { window.deminiaturize(nil) })
        try await expectCurrentState(controller, webView, model, "hidden app",
                                     leave: { app.hide(nil) }, comeBack: { app.unhideWithoutActivation() })

        window.close()
        app.hide(nil)
        try await waitUntil("app hidden") { app.isHidden }
        model.overlayVisible.toggle()
        app.unhideWithoutActivation()
        try await Task.sleep(for: .seconds(1))
        XCTAssertNil(controller.lastPushed, "a closed Console got a snapshot")
        let count = try await pushes(webView)
        XCTAssertEqual(count, 2, "a closed Console got a snapshot")
    }

    /// Takes the window off the screen and brings it back twice: with a change meanwhile, and without.
    private func expectCurrentState(_ controller: ConsoleWindowController, _ webView: WKWebView,
                                    _ model: ShellModel, _ what: String,
                                    leave: () -> Void, comeBack: () -> Void) async throws {
        let window = try XCTUnwrap(controller.window)
        let start = try await pushes(webView)
        for changes in [true, false] {
            let before = controller.lastPushed
            leave()
            try await waitUntil("\(what): off screen") { !window.isVisible }
            if changes { model.overlayVisible.toggle() }
            // Longer than the throttle, so the change has been dropped before the window is back.
            try await Task.sleep(for: .seconds(1))
            XCTAssertEqual(controller.lastPushed, before, "\(what): sent while off screen")
            comeBack()
            try await waitUntil("\(what): on screen") { window.isVisible && !window.isMiniaturized }
            if changes {
                try await waitUntil("\(what): current state") { controller.lastPushed != before }
            }
            try await Task.sleep(for: .seconds(1))
            let count = try await pushes(webView)
            XCTAssertEqual(count, start + 1, "\(what): an unchanged snapshot is not sent again")
        }
    }

    private func pushes(_ webView: WKWebView) async throws -> Int {
        let count = try await webView.evaluateJavaScript("window.pushes")
        return try XCTUnwrap(count as? Int)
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
