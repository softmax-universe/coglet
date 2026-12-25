import WebKit
import XCTest
@testable import Softmax

/// Table or Map, the stream filters and Load/Pure are still there when the Console opens again.
@MainActor
final class ConsoleChoicesTests: XCTestCase {
    func testViewStreamsAndLensSurviveANewController() async throws {
        let suite = "ConsoleChoicesTests.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer {
            defaults.removePersistentDomain(forName: suite)
            NSWindow.removeFrame(usingName: suite)
        }
        let first = makeController(defaults, frameName: suite)
        first.show()
        defer { first.window?.close() }
        let firstPage = try XCTUnwrap(first.window?.contentView as? WKWebView)
        try await waitUntil("first page") { first.isPageReady && first.lastPushed != nil }

        _ = try await firstPage.evaluateJavaScript("""
            document.querySelector('.obs-view-toggle').click();
            document.querySelector('[data-stream="exceptions"]').click();
            [...document.querySelectorAll('.obs-topbar button')].find(b => b.textContent === 'Pure').click();
            true
            """)
        try await waitUntil("choices saved") {
            let values = first.layoutStore.values
            return values["coglet-console-view"] == "map" && values["coglet-console-lens"] == "pure"
                && values["coglet-console-streams"]?.contains("\"exceptions\":true") == true
        }
        first.window?.close()

        let second = makeController(defaults, frameName: suite)
        second.show()
        defer { second.window?.close() }
        let secondPage = try XCTUnwrap(second.window?.contentView as? WKWebView)
        try await waitUntil("second page") { second.isPageReady && second.lastPushed != nil }
        let restored = try await secondPage.evaluateJavaScript("""
            [document.querySelector('.obs-root').classList.contains('table-view'),
             document.querySelector('[data-stream="exceptions"]').getAttribute('aria-pressed'),
             [...document.querySelectorAll('.obs-topbar button')].find(b => b.textContent === 'Pure').getAttribute('aria-pressed')
            ].join()
            """)
        XCTAssertEqual(restored as? String, "false,true,true")
    }

    private func makeController(_ defaults: UserDefaults, frameName: String) -> ConsoleWindowController {
        let controller = ConsoleWindowController(model: ShellModel(testing: true), onVisibilityChanged: {})
        controller.layoutStore = ConsoleLayoutStore(defaults: defaults)
        controller.frameAutosaveName = frameName
        return controller
    }

    private struct TimedOut: Error { let what: String }

    private func waitUntil(_ what: String, _ condition: () -> Bool) async throws {
        let deadline = ContinuousClock.now + .seconds(20)
        while !condition() {
            guard ContinuousClock.now < deadline else { throw TimedOut(what: what) }
            try await Task.sleep(for: .milliseconds(100))
        }
    }
}
