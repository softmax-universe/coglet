import WebKit
import XCTest
@testable import Softmax

/// Table or Map, the stream filters, Load/Pure and the text size are still there when the Console
/// opens again.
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

    func testCommandKeysChangeTheTextSizeWithinLimitsAndItIsKept() throws {
        let suite = "ConsoleChoicesTests.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer {
            defaults.removePersistentDomain(forName: suite)
            NSWindow.removeFrame(usingName: suite)
        }
        let first = makeController(defaults, frameName: suite)
        first.show()
        defer { first.window?.close() }
        let window = try XCTUnwrap(first.window)
        let page = try XCTUnwrap(window.contentView as? ConsoleWebView)
        XCTAssertEqual(page.pageZoom, 1, accuracy: 0.001)

        XCTAssertTrue(try press("=", in: window))
        XCTAssertEqual(page.pageZoom, 1.1, accuracy: 0.001)
        XCTAssertTrue(try press("+", [.command, .shift], in: window))
        XCTAssertEqual(page.pageZoom, 1.25, accuracy: 0.001)
        XCTAssertTrue(try press("-", in: window))
        XCTAssertEqual(page.pageZoom, 1.1, accuracy: 0.001)
        XCTAssertTrue(try press("0", in: window))
        XCTAssertEqual(page.pageZoom, 1, accuracy: 0.001)

        for _ in ConsoleWebView.zoomSteps { XCTAssertTrue(try press("-", in: window)) }
        XCTAssertEqual(page.pageZoom, 0.8, accuracy: 0.001)
        for _ in ConsoleWebView.zoomSteps { XCTAssertTrue(try press("=", in: window)) }
        XCTAssertEqual(page.pageZoom, 1.5, accuracy: 0.001)
        window.close()

        let second = makeController(defaults, frameName: suite)
        second.show()
        defer { second.window?.close() }
        let secondPage = try XCTUnwrap(second.window?.contentView as? ConsoleWebView)
        XCTAssertEqual(secondPage.pageZoom, 1.5, accuracy: 0.001)
    }

    func testATestingShellKeepsNoTextSize() throws {
        let before = UserDefaults.standard.object(forKey: ConsoleWebView.zoomDefaultsKey) as? Double
        let controller = ConsoleWindowController(model: ShellModel(testing: true), onVisibilityChanged: {})
        controller.show()
        defer { controller.window?.close() }
        let window = try XCTUnwrap(controller.window)
        XCTAssertTrue(try press("=", in: window))
        XCTAssertEqual(UserDefaults.standard.object(forKey: ConsoleWebView.zoomDefaultsKey) as? Double, before)
    }

    /// A key press as AppKit offers it to the window's views before the menu.
    private func press(_ key: String, _ flags: NSEvent.ModifierFlags = .command, in window: NSWindow) throws -> Bool {
        let event = try XCTUnwrap(NSEvent.keyEvent(
            with: .keyDown, location: .zero, modifierFlags: flags, timestamp: 0, windowNumber: window.windowNumber,
            context: nil, characters: key, charactersIgnoringModifiers: key, isARepeat: false, keyCode: 0))
        return window.performKeyEquivalent(with: event)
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
