import XCTest

/// Scroll the real 760 pt window, including a saved editor and a shown validation error.
final class PluginSettingsLayoutTests: XCTestCase {
    @MainActor
    func testPluginEditorsAndNoticesStayReachableAtBothTextSizesAndAppearances() throws {
        for appearance in ["Light", "Dark"] {
            for scale in ["1.0", "1.6"] {
                let app = XCUIApplication()
                app.launchArguments = ["--ui-testing", "-appearance", appearance, "-textScale", scale,
                                       "-plugins.enabled.voice.screen-sharing", "YES"]
                app.launch()
                defer { app.terminate() }
                let welcome = app.windows["Welcome to Softmax"]
                XCTAssertTrue(welcome.waitForExistence(timeout: 10))
                welcome.buttons["onboarding.open_settings"].click()
                let window = app.windows["Softmax Settings"]
                XCTAssertTrue(window.waitForExistence(timeout: 5))
                XCTAssertEqual(window.frame.width, 760, accuracy: 1)
                window.buttons["settings.tab.plugins"].click()
                let scroll = window.scrollViews.firstMatch
                let prefix = "settings.plugins.screen-sharing."
                // An empty new name exercises the real Add validation path, not a fake error label.
                let add = window.buttons[prefix + "new.add"]
                reveal(add, in: scroll)
                add.click()
                let error = window.staticTexts["Enter a name."]
                reveal(error, in: scroll)
                XCTAssertTrue(error.exists)
                // Exercise the existing seeded saved editor without invoking Save or Remove.
                for row in ["seed-mac-mini-one", "new"] {
                    var previous: CGRect?
                    for field in ["name", "aliases", "host"] {
                        let element = window.textFields[prefix + row + "." + field]
                        reveal(element, in: scroll)
                        XCTAssertGreaterThan(element.frame.width, 400, "Field squeezed: \(row).\(field)")
                        if let previous {
                            // A reveal may scroll, so compare X containment separately, not absolute Y.
                            XCTAssertEqual(element.frame.width, previous.width, accuracy: 1)
                        }
                        previous = element.frame
                    }
                    for action in row == "new" ? ["add"] : ["save", "remove"] {
                        reveal(window.buttons[prefix + row + "." + action], in: scroll)
                    }
                }
                for text in ["Nothing new found on this network.", "No verified adapters installed."] {
                    reveal(window.staticTexts[text], in: scroll)
                }
                reveal(window.buttons["settings.adapters.refresh"], in: scroll)
                let image = XCTAttachment(screenshot: window.screenshot())
                image.name = "plugins-\(appearance)-\(scale)"
                image.lifetime = .keepAlways
                addAttachment(image)
                app.terminate()
            }
        }
    }

    @MainActor
    func testGooglePageNavigationAndGmailOnlyControlsStayReachable() throws {
        for appearance in ["Light", "Dark"] {
            for scale in ["1.0", "1.6"] {
                let app = XCUIApplication()
                app.launchArguments = ["--ui-testing", "-appearance", appearance, "-textScale", scale,
                                       "-plugins.enabled.gmail", "NO"]
                app.launch()
                defer { app.terminate() }
                let welcome = app.windows["Welcome to Softmax"]
                XCTAssertTrue(welcome.waitForExistence(timeout: 10))
                welcome.buttons["onboarding.open_settings"].click()
                let window = app.windows["Softmax Settings"]
                XCTAssertTrue(window.waitForExistence(timeout: 5))
                window.buttons["settings.tab.plugins"].click()
                let scroll = window.scrollViews.firstMatch
                let open = window.buttons["settings.plugins.google.open"]
                reveal(open, in: scroll)
                open.click() // Navigation only; do not press Add or enable Gmail.
                reveal(window.buttons["settings.plugins.google.back"], in: scroll)
                reveal(window.buttons["settings.plugins.google.add"], in: scroll)
                reveal(window.staticTexts["Each one below asks for its own read-only sign-in, and is off until you switch it on."], in: scroll)
                // Every product's switch is reachable and none is pressed.
                for product in ["calendar", "drive", "docs", "sheets", "slides", "contacts", "tasks"] {
                    reveal(window.descendants(matching: .any)["settings.plugins.google.google\(product).enabled"].firstMatch,
                           in: scroll)
                }
                let privacy = window.buttons["settings.plugins.google.privacy"]
                reveal(privacy, in: scroll)
                privacy.click()
                reveal(window.staticTexts["Google will ask to let Composio read, send and delete your mail. Softmax only searches and reads."].firstMatch, in: scroll)
                let back = window.buttons["settings.plugins.google.back"]
                reveal(back, in: scroll)
                back.click()
                reveal(window.buttons["settings.plugins.google.open"], in: scroll)
                XCTAssertFalse(window.buttons["settings.plugins.google.add"].exists)
                app.terminate()
            }
        }
    }

    private func addAttachment(_ attachment: XCTAttachment) { add(attachment) }

    @MainActor
    private func reveal(_ element: XCUIElement, in scroll: XCUIElement) {
        for _ in 0..<40 {
            if element.exists && scroll.frame.contains(element.frame) && element.isHittable { break }
            let above = element.exists && element.frame.midY < scroll.frame.midY
            scroll.scroll(byDeltaX: 0, deltaY: above ? 200 : -200)
        }
        XCTAssertTrue(element.exists, "Missing \(element)")
        XCTAssertTrue(scroll.frame.contains(element.frame), "Clipped \(element)")
        XCTAssertTrue(element.isHittable, "Unreachable \(element)")
    }
}
