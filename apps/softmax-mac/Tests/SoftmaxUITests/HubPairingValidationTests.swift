import AppKit
import XCTest

/// Real mounted sheet, native editing and enabled-state checks; never enrolls.
final class HubPairingValidationTests: XCTestCase {
    @MainActor
    func testPairingValidationLightStandard() throws { try exercise("Light", "1.0") }
    @MainActor
    func testPairingValidationDarkStandard() throws { try exercise("Dark", "1.0") }
    @MainActor
    func testPairingValidationLightLargest() throws { try exercise("Light", "1.6") }
    @MainActor
    func testPairingValidationDarkLargest() throws { try exercise("Dark", "1.6") }

    @MainActor
    private func replace(_ field: XCUIElement, with value: String) {
        XCTAssertTrue(field.waitForExistence(timeout: 5))
        // The expanded form scrolls; native AX can retain offscreen fields.
        let scroll = XCUIApplication().sheets.firstMatch.scrollViews.firstMatch
        for _ in 0..<12 {
            if field.isHittable && scroll.frame.contains(field.frame) { break }
            let delta: CGFloat = field.frame.minY < scroll.frame.minY ? 80 : -80
            scroll.scroll(byDeltaX: 0, deltaY: delta)
        }
        field.click()
        field.typeKey("a", modifierFlags: .command)
        field.typeKey(.delete, modifierFlags: [])
        if !value.isEmpty { field.typeText(value) }
    }

    @MainActor
    private func exercise(_ appearance: String, _ scale: String) throws {
        let app = XCUIApplication()
        app.launchArguments = ["--ui-testing", "-appearance", appearance, "-textScale", scale]
        app.launch()
        defer { app.terminate() }
        let welcome = app.windows["Welcome to Softmax"]
        XCTAssertTrue(welcome.waitForExistence(timeout: 10))
        welcome.buttons["Continue"].click()
        welcome.buttons["Open Settings…"].click()
        let settings = app.windows["Softmax Settings"]
        XCTAssertTrue(settings.waitForExistence(timeout: 5))
        settings.buttons["settings.tab.connections"].click()
        let pair = settings.buttons["settings.hub.pair"]
        XCTAssertTrue(pair.waitForExistence(timeout: 5))
        pair.click()
        let sheet = app.sheets.firstMatch
        XCTAssertTrue(sheet.waitForExistence(timeout: 5))
        let feedback = sheet.staticTexts["hub.pairing.validation"]
        let connect = sheet.buttons["settings.hub.pairing.connect"]
        XCTAssertFalse(feedback.exists, "Untouched input must be quiet")
        XCTAssertFalse(connect.isEnabled)
        let code = sheet.secureTextFields["settings.hub.pairing.code"]
        replace(code, with: "invalid-envelope")
        XCTAssertTrue(feedback.waitForExistence(timeout: 5))
        XCTAssertTrue(feedback.label.contains("JSON"))
        XCTAssertFalse(feedback.label.contains("invalid-envelope"))
        XCTAssertFalse(connect.isEnabled)
        try audit(app, sheet: sheet, feedback: feedback, tag: appearance + scale + "-code")
        let envelope = "{\"name\":\"Test router\",\"hub\":\"" + String(repeating: "a", count: 64)
            + "\",\"addresses\":[\"127.0.0.1:443\"]}"
        replace(code, with: envelope)
        XCTAssertTrue(feedback.waitForNonExistence(timeout: 5))
        XCTAssertTrue(connect.isEnabled)

        let manualID = "settings.hub.pairing.manual"
        let identified = sheet.disclosureTriangles[manualID]
        let triangle = identified.exists ? identified
            : sheet.descendants(matching: .any).matching(identifier: manualID).firstMatch.disclosureTriangles.firstMatch
        triangle.click()
        XCTAssertTrue(feedback.waitForExistence(timeout: 5))
        XCTAssertTrue(feedback.label.hasPrefix("Router name:"))
        replace(sheet.textFields["settings.hub.pairing.router_name"], with: "Test router")
        XCTAssertTrue(feedback.label.hasPrefix("Pinned router node ID:"))
        replace(sheet.textFields["settings.hub.pairing.router_node"], with: String(repeating: "a", count: 64))
        let addresses = sheet.textFields["settings.hub.pairing.router_addresses"]
        replace(addresses, with: "invalid-address")
        XCTAssertTrue(feedback.label.hasPrefix("Router addresses:"))
        XCTAssertFalse(feedback.label.contains("invalid-address"))
        XCTAssertFalse(connect.isEnabled)
        try audit(app, sheet: sheet, feedback: feedback, tag: appearance + scale + "-manual")
        replace(addresses, with: "127.0.0.1:443")
        XCTAssertTrue(feedback.waitForNonExistence(timeout: 5))
        XCTAssertTrue(connect.isEnabled)
        let relay = sheet.textFields["settings.hub.pairing.relay_url"]
        replace(relay, with: "http://invalid.example")
        XCTAssertTrue(feedback.waitForExistence(timeout: 5))
        XCTAssertTrue(feedback.label.hasPrefix("Relay URL:"))
        XCTAssertFalse(connect.isEnabled)
        replace(relay, with: "")
        XCTAssertTrue(feedback.waitForNonExistence(timeout: 5))
        XCTAssertTrue(connect.isEnabled)
        replace(addresses, with: "invalid-address")
        sheet.buttons["settings.hub.pairing.cancel"].click()
        XCTAssertTrue(sheet.waitForNonExistence(timeout: 5))
        pair.click()
        XCTAssertTrue(sheet.waitForExistence(timeout: 5))
        XCTAssertFalse(feedback.exists, "Reopen must clear transient validation")
        XCTAssertFalse(connect.isEnabled)
        sheet.buttons["settings.hub.pairing.cancel"].click()
    }

    @MainActor
    private func audit(_ app: XCUIApplication, sheet: XCUIElement, feedback: XCUIElement, tag: String) throws {
        let scroll = sheet.scrollViews.firstMatch
        // Long copy lives in the scrolling body, never over the fixed actions.
        for _ in 0..<12 {
            if scroll.frame.contains(feedback.frame) { break }
            scroll.scroll(byDeltaX: 0, deltaY: -80)
        }
        XCTAssertGreaterThan(feedback.frame.height, 0)
        XCTAssertGreaterThan(feedback.frame.width, 0)
        XCTAssertGreaterThanOrEqual(feedback.frame.minX, scroll.frame.minX)
        XCTAssertLessThanOrEqual(feedback.frame.maxX, scroll.frame.maxX)
        XCTAssertTrue(scroll.frame.contains(feedback.frame), "Long validation must be fully revealable")
        let connect = sheet.buttons["settings.hub.pairing.connect"]
        XCTAssertTrue(sheet.frame.contains(connect.frame))
        XCTAssertLessThanOrEqual(feedback.frame.maxY, connect.frame.minY)
        // Native contrast / text-clipping audits use the actual rendered sheet.
        try app.performAccessibilityAudit(for: [.contrast, .textClipped])
        let attachment = XCTAttachment(screenshot: sheet.screenshot())
        attachment.name = "pairing-validation-" + tag
        attachment.lifetime = .keepAlways
        add(attachment)
    }
}
