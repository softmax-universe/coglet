import AppKit
import XCTest

/// Runs with the full SoftmaxUITests target in softmax-mac-deep (mac-ci).
/// Do not use isHittable or horizontal intersection to select samples: doing
/// so would silently omit exactly the controls that overflow the viewport.
final class SettingsLayoutTests: XCTestCase {
    @MainActor
    func testAllSettingsRoutesFitDefaultContentWidth() throws {
        let app = XCUIApplication()
        app.launchArguments = ["--ui-testing", "-appearance", "Light", "-textScale", "1.0"]
        let plugins = ["voice.app-launcher", "voice.screen-sharing", "music-control",
                       "system", "applescript", "reminders", "calendar", "slack", "github", "gmail", "clipboard"]
        for id in plugins { app.launchArguments += ["-plugins.enabled." + id, "YES"] }
        app.launch()
        defer { app.terminate() }
        let welcome = app.windows["Welcome to Softmax"]
        XCTAssertTrue(welcome.waitForExistence(timeout: 10))
        welcome.buttons["onboarding.open_settings"].click()
        let window = app.windows["Softmax Settings"]
        XCTAssertTrue(window.waitForExistence(timeout: 5))
        XCTAssertEqual(window.frame.width, 760, accuracy: 1)
        // The titled window's frame includes chrome; its content is 540 pt tall.
        XCTAssertGreaterThanOrEqual(window.frame.height, 540)
        XCTAssertLessThan(window.frame.height, 580)

        for route in ["general", "voice", "permissions", "connections", "plugins"] {
            let tab = window.buttons["settings.tab." + route]
            XCTAssertTrue(tab.exists, route)
            tab.click()
            let scroll = window.scrollViews.firstMatch
            XCTAssertTrue(scroll.waitForExistence(timeout: 5), route)
            var previous = ""
            var reachedEnd = false
            var seen = Set<String>()
            // Audit the whole document, not just the first (short) viewport.
            for _ in 0..<60 {
                let viewport = scroll.frame
                // One snapshot of the whole tree. Asking for each element's
                // attributes on its own takes minutes over five routes.
                let snapshot = try window.snapshot()
                let windowFrame = snapshot.frame
                var pending: [any XCUIElementSnapshot] = [snapshot]
                var sidebar: [String: CGRect] = [:]
                let sidebarIDs = ["settings.tab.general", "settings.tab.permissions", "settings.tab.plugins",
                                  "settings.shortcuts.open", "settings.search"]
                var signature = ""
                while let element = pending.popLast() {
                    pending.append(contentsOf: element.children)
                    if sidebarIDs.contains(element.identifier) {
                        sidebar[element.identifier] = element.frame
                    }
                    let kind = element.elementType
                    guard [.button, .switch, .checkBox, .radioButton, .textField,
                           .popUpButton, .staticText, .slider, .segmentedControl].contains(kind) else { continue }
                    let frame = element.frame
                    guard !frame.isEmpty, frame.maxY > viewport.minY,
                          frame.minY < viewport.maxY else { continue }
                    let description = "\(route): \(element.identifier) \(element.label) \(frame)"
                    XCTAssertGreaterThan(frame.minX, windowFrame.minX, description)
                    XCTAssertLessThan(frame.maxX, windowFrame.maxX, description)
                    signature += description
                    seen.insert(element.identifier)
                }
                // Sidebar remains inside the content even on the widest page.
                for id in ["settings.tab.general", "settings.tab.permissions", "settings.tab.plugins",
                           "settings.shortcuts.open", "settings.search"] {
                    let element = window.descendants(matching: .any)[id].firstMatch
                    XCTAssertTrue(element.exists, id)
                    XCTAssertGreaterThan(element.frame.minX, windowFrame.minX, id)
                    XCTAssertLessThan(element.frame.maxX, scroll.frame.minX, id)
                }
                if signature == previous { reachedEnd = true; break }
                previous = signature
                scroll.scroll(byDeltaX: 0, deltaY: -240)
            }
            XCTAssertTrue(reachedEnd, "Must reach the bottom of \(route)")
            XCTAssertFalse(seen.isEmpty, "Must inspect actual native controls for \(route)")
            if route == "plugins" {
                for id in plugins {
                    XCTAssertTrue(seen.contains("settings.plugins." + id + ".enabled"), id)
                }
                XCTAssertTrue(seen.contains("settings.plugins.music-control.spotify.client-id"))
                XCTAssertTrue(seen.contains("settings.plugins.slack.account"))
                XCTAssertTrue(seen.contains("settings.plugins.screen-sharing.new.add"))
            }
        }
    }
}
