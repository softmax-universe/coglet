import AppKit
import XCTest

final class CommandPaletteLayoutTests: XCTestCase {
    /// Measure full, untruncated text against the exposed content region. This
    /// complements containment/hittability, which can pass for clipped glyphs.
    @MainActor
    private func assertTextFits(_ text: String, in frame: CGRect, fontSize: CGFloat,
                                file: StaticString = #filePath, line: UInt = #line) {
        XCTAssertFalse(text.isEmpty, file: file, line: line)
        XCTAssertGreaterThan(frame.width, 0, file: file, line: line)
        let attributes: [NSAttributedString.Key: Any] = [.font: NSFont.systemFont(ofSize: fontSize)]
        // Accessibility frames are whole points: allow one before wrapping.
        let required = (text as NSString).boundingRect(
            with: CGSize(width: max(1, frame.width + 1), height: .greatestFiniteMagnitude),
            options: [.usesLineFragmentOrigin, .usesFontLeading], attributes: attributes)
        XCTAssertLessThanOrEqual(ceil(required.width), frame.width + 1,
                                 "Text overflows horizontally: \(text)", file: file, line: line)
        XCTAssertLessThanOrEqual(ceil(required.height), frame.height + 1,
                                 "Text overflows vertically: \(text)", file: file, line: line)
    }

    @MainActor
    func testPaletteGeometryContrastAndFreshSearch() throws {
        let display = CGMainDisplayID()
        let original = try XCTUnwrap(CGDisplayCopyDisplayMode(display))
        let modes = CGDisplayCopyAllDisplayModes(display, nil) as? [CGDisplayMode] ?? []
        let mode = try XCTUnwrap(modes.filter {
            $0.isUsableForDesktopGUI() && $0.pixelWidth == $0.width && $0.pixelHeight == $0.height
                && $0.width >= 1024 && $0.height >= 768
        }.min { $0.width * $0.height < $1.width * $1.height }, "A real 1x display is required")
        XCTAssertEqual(CGDisplaySetDisplayMode(display, mode, nil), .success)
        defer { XCTAssertEqual(CGDisplaySetDisplayMode(display, original, nil), .success) }
        XCTAssertEqual(try XCTUnwrap(NSScreen.main).backingScaleFactor, 1)

        for appearance in ["Light", "Dark"] {
            for scale in ["1.0", "1.3", "1.6"] {
                let app = XCUIApplication()
                app.launchArguments = ["--ui-testing", "-appearance", appearance, "-textScale", scale]
                app.launch()
                defer { app.terminate() }
                let welcome = app.windows["Welcome to Softmax"]
                XCTAssertTrue(welcome.waitForExistence(timeout: 10))
                welcome.typeKey("k", modifierFlags: .command)
                let palette = app.descendants(matching: .any).matching(identifier: "Softmax Commands").firstMatch
                XCTAssertTrue(palette.waitForExistence(timeout: 5))
                app.activate()
                let search = palette.textFields["Search commands and settings"]
                XCTAssertTrue(search.exists)
                XCTAssertTrue(palette.frame.contains(search.frame))
                XCTAssertEqual(search.frame.height, CGFloat(27 + 10 * (Double(scale)! - 1) / 0.6), accuracy: 0.5)
                // macOS exposes static text as the element's value, not its label.
                let hint = palette.staticTexts.matching(NSPredicate(format: "value CONTAINS %@", "results ·")).firstMatch
                XCTAssertTrue(hint.exists)
                XCTAssertTrue(palette.frame.contains(hint.frame), "The complete hint must fit")
                // The hint wraps within the content width (20pt padding per side);
                // its frame must be tall enough for every line at that width.
                let hintRegion = CGRect(x: hint.frame.minX, y: hint.frame.minY,
                                        width: palette.frame.width - 40, height: hint.frame.height)
                assertTextFits(try XCTUnwrap(hint.value as? String), in: hintRegion,
                               fontSize: 11 * CGFloat(Double(scale)!))
                // Reserve the native field's horizontal chrome around its placeholder.
                assertTextFits("Search commands and settings", in: search.frame.insetBy(dx: 6, dy: 0),
                               fontSize: 14 * CGFloat(Double(scale)!))
                let scroll = palette.scrollViews.firstMatch
                XCTAssertTrue(scroll.exists)
                let rows = palette.buttons.matching(NSPredicate(format: "identifier BEGINSWITH %@", "command_palette.command."))
                XCTAssertGreaterThan(rows.count, 0)
                for index in 0..<rows.count {
                    let row = rows.element(boundBy: index)
                    XCTAssertTrue(scroll.frame.contains(row.frame), "Selected row must be fully visible: \(row.label)")
                    XCTAssertTrue(row.isHittable)
                    // Only the selected row's frame includes its 8pt padding.
                    XCTAssertTrue(row.isSelected, "Arrow keys must select each row in turn: \(row.label)")
                    assertTextFits(row.label, in: row.frame.insetBy(dx: 8, dy: 8),
                                   fontSize: 14 * CGFloat(Double(scale)!))
                    palette.typeKey(.downArrow, modifierFlags: [])
                }
                XCTAssertTrue(scroll.frame.contains(palette.buttons["About Softmax"].frame))
                // macOS exposes contrast auditing, but not the iOS/Catalyst
                // textClipped audit. Check text geometry with AppKit below.
                // The audit covers the whole app. Welcome is inactive and covered
                // here, and has its own audit, so judge the palette's elements only.
                let own = palette.descendants(matching: .any).allElementsBoundByIndex.map(\.frame)
                try app.performAccessibilityAudit(for: .contrast) { issue in
                    if let element = issue.element, element.exists,
                       !own.contains(element.frame) { return true }
                    XCTFail("\(appearance) / \(scale): \(issue.detailedDescription); \(String(describing: issue.element))")
                    return true
                }
                let image = XCTAttachment(screenshot: palette.screenshot())
                image.name = "palette-1x-\(appearance)-\(scale)"
                image.lifetime = .keepAlways
                add(image)
                palette.typeText("privacy")
                palette.typeKey(.escape, modifierFlags: [])
                XCTAssertTrue(palette.waitForNonExistence(timeout: 5))
                welcome.typeKey("k", modifierFlags: .command)
                XCTAssertTrue(palette.waitForExistence(timeout: 5))
                XCTAssertEqual(search.value as? String ?? "", "", "Every opening starts with an empty search")
                palette.typeText("about")
                palette.typeKey(.return, modifierFlags: [])
                let about = app.windows["About Softmax"]
                XCTAssertTrue(about.waitForExistence(timeout: 5))
                // Keyboard routing proves that the command target received focus.
                about.typeKey("k", modifierFlags: .command)
                XCTAssertTrue(palette.waitForExistence(timeout: 5))
                palette.typeKey(.escape, modifierFlags: [])
                XCTAssertTrue(palette.waitForNonExistence(timeout: 5))
                app.terminate()
            }
        }
    }
}
