import AppKit
import WebKit
import XCTest
@testable import Softmax

/// The Console keeps the person's layout choices and window frame, and nothing else.
@MainActor
final class ConsoleLayoutTests: XCTestCase {
    func testOnlyKnownKeysWithShortValuesAreKept() throws {
        let suite = "ConsoleLayoutTests.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let store = ConsoleLayoutStore(defaults: defaults)
        func save(_ key: String, _ value: Any) -> Any? {
            store.handle(["kind": "save", "key": key, "value": value] as [String: Any])
        }
        XCTAssertNotNil(save("coglet-console-table", "list"))
        XCTAssertNil(save("coglet-console-other", "x"), "unknown key")
        XCTAssertNil(save("snapshot", "{}"), "unknown key")
        let long = String(repeating: "x", count: ConsoleLayoutStore.maxValueBytes + 1)
        XCTAssertNil(save("coglet-console-table", long), "long value")
        XCTAssertNil(save("coglet-console--side", 420), "not a string")
        XCTAssertNil(store.handle(["kind": "save", "key": "coglet-console-table"]))
        XCTAssertNil(store.handle(["kind": "load", "extra": 1] as [String: Any]))
        XCTAssertNil(store.handle("load"))
        XCTAssertEqual(store.values, ["coglet-console-table": "list"])
        XCTAssertEqual(store.handle(["kind": "load"]) as? [String: String], store.values)

        // What something else wrote there never reaches the page.
        defaults.set(["snapshot": "{}", "coglet-console-window": long], forKey: ConsoleLayoutStore.defaultsKey)
        XCTAssertEqual(store.values, [:])

        XCTAssertNotNil(save("coglet-console--side", "500"))
        XCTAssertNotNil(save("coglet-console--side", NSNull()))
        XCTAssertEqual(store.values, [:])
    }

    func testActiveOnlyIsKept() throws {
        let suite = "ConsoleLayoutTests.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let saved = ConsoleLayoutStore(defaults: defaults)
            .handle(["kind": "save", "key": "coglet-console-active", "value": "on"])
        XCTAssertEqual(saved as? String, "ok")
        XCTAssertEqual(ConsoleLayoutStore(defaults: defaults).values, ["coglet-console-active": "on"])
    }

    func testChoiceAndWindowFrameSurviveANewController() async throws {
        let suite = "ConsoleLayoutTests.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        // AppKit keeps frames in the standard defaults only, so the test frame has a name of its own.
        defer {
            defaults.removePersistentDomain(forName: suite)
            NSWindow.removeFrame(usingName: suite)
        }
        let first = makeController(defaults, frameName: suite)
        first.show()
        defer { first.window?.close() }
        let firstPage = try XCTUnwrap(first.window?.contentView as? WKWebView)
        // The headings are there once the first snapshot is.
        try await waitUntil("first page") { first.isPageReady && first.lastPushed != nil }

        _ = try await firstPage.evaluateJavaScript(
            "[...document.querySelectorAll('.tp-shape button')].find(b => b.textContent === 'List').click(); true")
        try await waitUntil("choice saved") {
            first.layoutStore.values["coglet-console-table"] == "list"
        }
        _ = try await firstPage.evaluateJavaScript(
            "document.querySelector('.tp-head [data-sort=\"word\"]').click(); true")
        try await waitUntil("sort saved") {
            first.layoutStore.values["coglet-console-sort"] == "word up"
        }
        let screen = try XCTUnwrap(NSScreen.main).visibleFrame
        first.window?.setFrame(NSRect(x: screen.minX + 20, y: screen.minY + 20, width: 800, height: 580), display: true)
        let frame = try XCTUnwrap(first.window?.frame)
        first.window?.close()

        let second = makeController(defaults, frameName: suite)
        second.show()
        defer { second.window?.close() }
        XCTAssertEqual(second.window?.frame, frame)
        let secondPage = try XCTUnwrap(second.window?.contentView as? WKWebView)
        try await waitUntil("second page") { second.isPageReady && second.lastPushed != nil }
        // The table read the choices as it was created.
        let pressed = try await secondPage.evaluateJavaScript(
            "[...document.querySelectorAll('.tp-shape button')].find(b => b.textContent === 'List').getAttribute('aria-pressed')")
        XCTAssertEqual(pressed as? String, "true")
        let sorted = try await secondPage.evaluateJavaScript(
            "document.querySelector('.tp-head [data-sort=\"word\"]').parentElement.getAttribute('aria-sort')")
        XCTAssertEqual(sorted as? String, "ascending")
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
