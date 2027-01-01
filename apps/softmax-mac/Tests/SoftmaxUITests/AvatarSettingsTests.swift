import AppKit
import XCTest

final class AvatarSettingsTests: XCTestCase {
    @MainActor
    func testCompactPreviewAndPandaPictureMatsInBothThemes() throws {
        for appearance in ["Light", "Dark"] {
            let app = XCUIApplication()
            app.launchArguments = ["--ui-testing", "-appearance", appearance,
                                   "-bearChoice", "biscuit", "-bearColorScheme", "panda"]
            app.launch()
            defer { app.terminate() }
            let welcome = app.windows["Welcome to Softmax"]
            XCTAssertTrue(welcome.waitForExistence(timeout: 10))
            welcome.buttons["onboarding.open_settings"].click()
            let window = app.windows["Softmax Settings"]
            XCTAssertTrue(window.waitForExistence(timeout: 5))
            window.buttons["settings.tab.avatar"].click()
            let scroll = window.scrollViews.firstMatch
            let first = window.buttons["settings.avatar.bear.classic"]
            let fourth = window.buttons["settings.avatar.bear.purl"]
            let next = window.buttons["settings.avatar.bear.pebble"]
            XCTAssertTrue(first.waitForExistence(timeout: 5))
            XCTAssertTrue(fourth.exists)
            XCTAssertTrue(next.exists)
            XCTAssertTrue(scroll.frame.contains(first.frame), "first row must be fully visible")
            XCTAssertTrue(scroll.frame.contains(fourth.frame), "whole first row must fit")
            XCTAssertGreaterThan(scroll.frame.intersection(next.frame).height, 20,
                                 "the next row must visibly start in the default window")
            func capture(_ name: String) {
                let attachment = XCTAttachment(screenshot: window.screenshot())
                attachment.name = "\(appearance.lowercased())-avatar-\(name)"
                attachment.lifetime = .keepAlways
                add(attachment)
            }
            capture("panda")
            first.click()
            XCTAssertEqual(first.value as? String, "Selected")
            capture("babybear")
            let panda = window.buttons["settings.avatar.colors.panda"]
            for _ in 0..<20 {
                if panda.exists && scroll.frame.contains(panda.frame) { break }
                scroll.scroll(byDeltaX: 0, deltaY: -160)
            }
            XCTAssertTrue(panda.exists)
            XCTAssertTrue(scroll.frame.contains(panda.frame), "Colors must remain reachable")
            capture("colors-scrolled")
            let localPack = window.buttons["settings.avatar.local_pack.choose"]
            for _ in 0..<20 {
                if localPack.exists && scroll.frame.contains(localPack.frame) { break }
                scroll.scroll(byDeltaX: 0, deltaY: -160)
            }
            XCTAssertTrue(localPack.exists)
            XCTAssertTrue(scroll.frame.contains(localPack.frame), "Local import must remain reachable below bundled choices")
            XCTAssertTrue(localPack.isEnabled)
            capture("local-pack-scrolled")
            app.terminate()
        }
    }

    @MainActor
    func testGridSelectionClassicAndSearchAtBothTextSizes() throws {
        for scale in ["1.0", "1.6"] {
            let app = XCUIApplication()
            app.launchArguments = ["--ui-testing", "-appearance", "Light", "-textScale", scale,
                                   "-bearChoice", "classic", "-bearColorScheme", "original"]
            app.launch()
            defer { app.terminate() }
            let welcome = app.windows["Welcome to Softmax"]
            XCTAssertTrue(welcome.waitForExistence(timeout: 10))
            welcome.buttons["onboarding.open_settings"].click()
            let window = app.windows["Softmax Settings"]
            XCTAssertTrue(window.waitForExistence(timeout: 5))
            let search = window.textFields["Search settings"]
            for word in ["avatar", "bear", "colors", "Bramble"] {
                search.click()
                search.typeKey("a", modifierFlags: .command)
                search.typeText(word)
                XCTAssertTrue(window.buttons["settings.tab.avatar"].exists, word)
            }
            search.typeKey("a", modifierFlags: .command)
            search.typeKey(.delete, modifierFlags: [])
            window.buttons["settings.tab.avatar"].click()
            let scroll = window.scrollViews.firstMatch
            func reveal(_ element: XCUIElement) {
                for _ in 0..<20 {
                    // Lazy grids do not expose offscreen tiles to AX. Do not
                    // request a frame until the element has been materialized.
                    if element.exists && scroll.frame.contains(element.frame) { break }
                    scroll.scroll(byDeltaX: 0, deltaY: -160)
                }
                XCTAssertTrue(element.exists)
            }
            let bramble = window.buttons["settings.avatar.bear.bramble"]
            reveal(bramble)
            bramble.click()
            XCTAssertEqual(bramble.value as? String, "Selected")
            let panda = window.buttons["settings.avatar.colors.panda"]
            reveal(panda)
            XCTAssertTrue(panda.isEnabled)
            panda.click()
            XCTAssertEqual(panda.value as? String, "Selected")
            for _ in 0..<8 { scroll.scroll(byDeltaX: 0, deltaY: 2000) }
            let classic = window.buttons["settings.avatar.bear.classic"]
            reveal(classic)
            classic.click()
            XCTAssertEqual(classic.value as? String, "Selected")
            reveal(panda)
            XCTAssertFalse(panda.isEnabled)
            XCTAssertTrue(window.staticTexts["Babybear keeps its own colors."].exists)
            app.terminate()
        }
    }
}
