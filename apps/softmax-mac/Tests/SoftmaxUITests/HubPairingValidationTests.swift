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
        reveal(field, in: scroll)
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
        let content = sheet.descendants(matching: .any).matching(identifier: "hub.pairing.sheet").firstMatch
        XCTAssertTrue(content.waitForExistence(timeout: 5))
        XCTAssertEqual(content.label, "Pair router", "The sheet content needs a useful native description")
        let feedback = sheet.staticTexts["hub.pairing.validation"]
        let connect = sheet.buttons["settings.hub.pairing.connect"]
        XCTAssertFalse(feedback.exists, "Untouched input must be quiet")
        XCTAssertFalse(connect.isEnabled)
        let code = sheet.secureTextFields["settings.hub.pairing.code"]
        replace(code, with: "invalid-envelope")
        XCTAssertTrue(feedback.waitForExistence(timeout: 5))
        XCTAssertTrue(text(feedback).contains("JSON"))
        XCTAssertFalse(text(feedback).contains("invalid-envelope"))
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
        try expandManual(triangle, in: sheet)
        revealFeedback(in: sheet)
        XCTAssertTrue(feedback.waitForExistence(timeout: 5))
        assertFeedback("Router name:", in: sheet)
        replace(sheet.textFields["settings.hub.pairing.router_name"], with: "Test router")
        assertFeedback("Pinned router node ID:", in: sheet)
        replace(sheet.textFields["settings.hub.pairing.router_node"], with: String(repeating: "a", count: 64))
        let addresses = sheet.textFields["settings.hub.pairing.router_addresses"]
        replace(addresses, with: "invalid-address")
        assertFeedback("Router addresses:", in: sheet)
        XCTAssertFalse(text(feedback).contains("invalid-address"))
        XCTAssertFalse(connect.isEnabled)
        try audit(app, sheet: sheet, feedback: feedback, tag: appearance + scale + "-manual")
        replace(addresses, with: "127.0.0.1:443")
        XCTAssertTrue(feedback.waitForNonExistence(timeout: 5))
        XCTAssertTrue(connect.isEnabled)
        let relay = sheet.textFields["settings.hub.pairing.relay_url"]
        replace(relay, with: "http://invalid.example")
        XCTAssertTrue(feedback.waitForExistence(timeout: 5))
        assertFeedback("Relay URL:", in: sheet)
        XCTAssertFalse(connect.isEnabled)
        replace(relay, with: "")
        XCTAssertTrue(feedback.waitForNonExistence(timeout: 5))
        XCTAssertTrue(connect.isEnabled)
        let invitation = sheet.secureTextFields["settings.hub.pairing.invitation"]
        replace(invitation, with: "invalid-invitation")
        XCTAssertTrue(feedback.waitForExistence(timeout: 5))
        assertFeedback("Invitation:", in: sheet)
        XCTAssertFalse(text(feedback).contains("invalid-invitation"))
        XCTAssertFalse(connect.isEnabled)
        replace(invitation, with: "")
        XCTAssertTrue(feedback.waitForNonExistence(timeout: 5))
        XCTAssertTrue(connect.isEnabled)
        replace(addresses, with: "invalid-address")
        sheet.buttons["settings.hub.pairing.cancel"].click()
        XCTAssertTrue(sheet.waitForNonExistence(timeout: 5))
        pair.click()
        XCTAssertTrue(sheet.waitForExistence(timeout: 5))
        XCTAssertFalse(feedback.exists, "Reopen must clear transient validation")
        XCTAssertFalse(connect.isEnabled)
        // Run the native audit last: macOS auditing can leave AX ancestors
        // disabled. It must not change the subsequent editing/disclosure proof.
        try expandManual(triangle, in: sheet)
        XCTAssertFalse(feedback.exists, "Mounting untouched manual fields is not an edit")
        replace(sheet.textFields["settings.hub.pairing.router_name"], with: "Test router")
        replace(sheet.textFields["settings.hub.pairing.router_node"], with: String(repeating: "a", count: 64))
        replace(sheet.textFields["settings.hub.pairing.router_addresses"], with: "invalid-address")
        try audit(app, sheet: sheet, feedback: feedback, tag: appearance + scale + "-final-manual", native: true)
    }

    @MainActor
    private func expandManual(_ triangle: XCUIElement, in sheet: XCUIElement) throws {
        let scroll = sheet.scrollViews.firstMatch
        // Clearing long code feedback changes the scroll document height. At
        // Largest the header can still exist in AX below the visible viewport;
        // coordinate clicks do not perform XCTest's automatic scroll-to-visible.
        reveal(triangle, in: scroll)
        XCTAssertTrue(isVerticallyVisible(triangle, in: scroll), "Manual header must be visible before clicking")
        // The AX frame starts left of the scroll view and widens with the label.
        // A fixed 26-point offset hits the chevron at both text sizes.
        triangle.coordinate(withNormalizedOffset: CGVector(dx: 0, dy: 0.5))
            .withOffset(CGVector(dx: 26, dy: 0)).click()
        let name = sheet.textFields["settings.hub.pairing.router_name"]
        guard name.waitForExistence(timeout: 5) else {
            XCTFail("Native manual disclosure must expand")
            throw NSError(domain: "PairingValidationDisclosure", code: 1)
        }
    }

    @MainActor
    private func text(_ element: XCUIElement) -> String {
        // AppKit static text exposes its content as AXValue, not necessarily
        // AXTitle (XCUIElement.label). Never include field values in failures.
        (element.value as? String) ?? element.label
    }

    @MainActor
    private func assertFeedback(_ prefix: String, in sheet: XCUIElement) {
        revealFeedback(in: sheet)
        let feedback = sheet.staticTexts["hub.pairing.validation"]
        let ready = XCTNSPredicateExpectation(predicate: NSPredicate { _, _ in
            feedback.exists && self.text(feedback).hasPrefix(prefix)
        }, object: nil)
        XCTAssertEqual(XCTWaiter.wait(for: [ready], timeout: 5), .completed,
            "Expected fixed field-specific validation after editing")
    }

    @MainActor
    private func revealFeedback(in sheet: XCUIElement) {
        reveal(sheet.staticTexts["hub.pairing.validation"], in: sheet.scrollViews.firstMatch)
    }

    /// Scrolling is vertical only. Native fields and disclosure headers have AX
    /// frames a few points wider than the scroll view, so full containment never
    /// holds for them and would keep scrolling a visible control away.
    @MainActor
    private func isVerticallyVisible(_ element: XCUIElement, in scroll: XCUIElement) -> Bool {
        element.exists && element.frame.minY >= scroll.frame.minY && element.frame.maxY <= scroll.frame.maxY
    }

    @MainActor
    private func reveal(_ element: XCUIElement, in scroll: XCUIElement) {
        for _ in 0..<12 {
            if isVerticallyVisible(element, in: scroll) { break }
            let above = element.exists && element.frame.minY < scroll.frame.minY
            scroll.scroll(byDeltaX: 0, deltaY: above ? 80 : -80)
        }
    }

    /// Identity of an element without its value, so entered text is never read.
    @MainActor
    private func key(_ node: any XCUIElementSnapshot) -> String {
        "\(node.elementType.rawValue)|\(node.identifier)|\(node.label)|\(NSStringFromRect(node.frame))"
    }

    @MainActor
    private func keys(_ node: any XCUIElementSnapshot) -> [String] {
        [key(node)] + node.children.flatMap { keys($0) }
    }

    @MainActor
    private func audit(_ app: XCUIApplication, sheet: XCUIElement, feedback: XCUIElement,
                       tag: String, native: Bool = false) throws {
        let scroll = sheet.scrollViews.firstMatch
        // Long copy lives in the scrolling body, never over the fixed actions.
        revealFeedback(in: sheet)
        XCTAssertGreaterThan(feedback.frame.height, 0)
        XCTAssertGreaterThan(feedback.frame.width, 0)
        XCTAssertGreaterThanOrEqual(feedback.frame.minX, scroll.frame.minX)
        XCTAssertLessThanOrEqual(feedback.frame.maxX, scroll.frame.maxX)
        XCTAssertTrue(scroll.frame.contains(feedback.frame), "Long validation must be fully revealable")
        let connect = sheet.buttons["settings.hub.pairing.connect"]
        XCTAssertTrue(sheet.frame.contains(connect.frame))
        XCTAssertLessThanOrEqual(feedback.frame.maxY, connect.frame.minY)
        try assertOneXContrast(feedback)
        if native {
            app.activate()
            // XCTest can only audit the whole app, including the Settings
            // window behind the sheet and system chrome. Those overlap the
            // sheet's rectangle, so scope by membership in the sheet's tree,
            // captured before the audit disturbs live handles.
            let members = Set(keys(try sheet.snapshot()))
            let sheetFrame = sheet.frame
            try app.performAccessibilityAudit { issue in
                // An unresolved element is nil, a stale handle or one without a
                // snapshot. Only parent/child issues are ignored then. Probe
                // existence first: snapshot() on a stale handle records an
                // XCTest failure that try? cannot undo.
                guard let element = issue.element, element.exists,
                      let node = try? element.snapshot() else {
                    print("Pairing audit unresolved issue: \(issue.compactDescription)")
                    return issue.auditType == .parentChild
                }
                // AppKit/SwiftUI wrap the sheet's content in an anonymous group
                // of exactly the sheet's size, outside our labelled group (whose
                // label is asserted above). It is not a product control.
                if issue.auditType == .sufficientElementDescription, node.elementType == .group,
                   node.identifier.isEmpty, node.label.isEmpty, node.frame == sheetFrame {
                    return true
                }
                let ours = node.identifier.hasPrefix("settings.hub.pairing.")
                    || node.identifier == "hub.pairing.validation"
                    || node.frame.isEmpty || members.contains(self.key(node))
                if ours {
                    // Type, identifier and geometry only; never entered values.
                    print("Pairing audit issue: \(issue.compactDescription); type \(node.elementType.rawValue); "
                        + "id \(node.identifier); frame \(node.frame)")
                }
                return !ours
            }
        }
        let attachment = XCTAttachment(screenshot: sheet.screenshot())
        attachment.name = "pairing-validation-" + tag
        attachment.lifetime = .keepAlways
        add(attachment)
    }

    /// Sample the rendered validation crop at one pixel per point, not Retina
    /// density. Require repeated ink pixels, rather than a single outlier.
    @MainActor
    private func assertOneXContrast(_ text: XCUIElement) throws {
        let source = try XCTUnwrap(NSBitmapImageRep(data: text.screenshot().pngRepresentation)?.cgImage)
        let width = Int(ceil(text.frame.width)), height = Int(ceil(text.frame.height))
        let context = try XCTUnwrap(CGContext(data: nil, width: width, height: height,
            bitsPerComponent: 8, bytesPerRow: width * 4, space: CGColorSpaceCreateDeviceRGB(),
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue))
        context.interpolationQuality = .high
        context.draw(source, in: CGRect(x: 0, y: 0, width: CGFloat(width), height: CGFloat(height)))
        let image = try XCTUnwrap(context.makeImage())
        let bitmap = NSBitmapImageRep(cgImage: image)
        var counts: [Int: Int] = [:]
        for y in 0..<height {
            for x in 0..<width {
                let color = try XCTUnwrap(bitmap.colorAt(x: x, y: y)?.usingColorSpace(.sRGB))
                let rgb = [color.redComponent, color.greenComponent, color.blueComponent]
                    .reduce(0) { ($0 << 8) | Int(($1 * 255).rounded()) }
                counts[rgb, default: 0] += 1
            }
        }
        let background = try XCTUnwrap(counts.max { $0.value < $1.value }?.key)
        func luminance(_ rgb: Int) -> Double {
            let values = [rgb >> 16 & 255, rgb >> 8 & 255, rgb & 255].map { value -> Double in
                let v = Double(value) / 255
                return v <= 0.04045 ? v / 12.92 : pow((v + 0.055) / 1.055, 2.4)
            }
            return values[0] * 0.2126 + values[1] * 0.7152 + values[2] * 0.0722
        }
        let bg = luminance(background)
        let ratios = counts.filter { $0.value >= 8 }.map { color, _ -> Double in
            let ink = luminance(color)
            return (max(bg, ink) + 0.05) / (min(bg, ink) + 0.05)
        }
        XCTAssertGreaterThanOrEqual(try XCTUnwrap(ratios.max()), 4.5, "Validation ink must meet WCAG AA at 1x")
    }
}
