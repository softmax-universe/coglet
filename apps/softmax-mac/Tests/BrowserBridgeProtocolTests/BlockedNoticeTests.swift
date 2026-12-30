import XCTest
import AppKit
#if canImport(SoftmaxBrowser)
import SoftmaxBrowser
#endif

/// Real AppKit windows and button actions.
@MainActor
final class BlockedNoticeTests: XCTestCase {
    private let presenter = BlockedNoticePresenter()

    private func card(_ notice: BlockedNotice) -> NSWindow? {
        NSApp.windows.first { $0.identifier?.rawValue == "softmax.blocked.\(notice.id)" && $0.isVisible }
    }
    private func views(_ view: NSView) -> [NSView] { [view] + view.subviews.flatMap(views) }
    private func buttons(_ window: NSWindow) -> [NSButton] {
        (window.contentView.map(views) ?? []).compactMap { $0 as? NSButton }.filter { !$0.isHiddenOrHasHiddenAncestor && !$0.title.isEmpty }
    }

    func testTheExtensionCardOffersNothingThatEnables() throws {
        _ = NSApplication.shared
        defer { presenter.dismissAll() }
        var acted = 0
        presenter.show(.extensionOff, turn: "a") { acted += 1 }
        let window = try XCTUnwrap(card(.extensionOff))
        XCTAssertEqual(buttons(window).map(\.title), ["OK"])
        XCTAssertEqual(window.level, .floating)
        XCTAssertTrue(window.collectionBehavior.contains(.canJoinAllSpaces))
        XCTAssertTrue(window.collectionBehavior.contains(.fullScreenAuxiliary))
        buttons(window)[0].performClick(nil)
        XCTAssertNil(card(.extensionOff))
        XCTAssertEqual(acted, 0)
    }

    func testOnlyAPressOfItsButtonActsAndReturnDoesNot() throws {
        _ = NSApplication.shared
        defer { presenter.dismissAll() }
        var acted = 0
        presenter.show(.noAccessibility, turn: "a") { acted += 1 }
        let window = try XCTUnwrap(card(.noAccessibility))
        XCTAssertEqual(acted, 0, "showing it does nothing")
        let later = try XCTUnwrap(buttons(window).first { $0.title == "Not now" })
        let open = try XCTUnwrap(buttons(window).first { $0.title == "Open Accessibility Settings" })
        XCTAssertEqual(later.keyEquivalent, "\r")
        XCTAssertEqual(open.keyEquivalent, "")
        open.performClick(nil)
        XCTAssertEqual(acted, 1)
        XCTAssertNil(card(.noAccessibility))
    }

    func testNotNowAndClosingChangeNothingAndTheTurnIsNotAskedAgain() throws {
        _ = NSApplication.shared
        defer { presenter.dismissAll() }
        var acted = 0
        presenter.show(.noAccessibility, turn: "a") { acted += 1 }
        let window = try XCTUnwrap(card(.noAccessibility))
        try XCTUnwrap(buttons(window).first { $0.title == "Not now" }).performClick(nil)
        presenter.show(.noAccessibility, turn: "a") { acted += 1 }
        XCTAssertNil(card(.noAccessibility))
        presenter.show(.noAccessibility, turn: "b") { acted += 1 }
        try XCTUnwrap(card(.noAccessibility)).performClose(nil)
        XCTAssertNil(card(.noAccessibility))
        XCTAssertEqual(acted, 0)
    }

    func testTimeoutDoesNotActOrAskAgainInTheSameTurn() async throws {
        _ = NSApplication.shared
        let short = BlockedNoticePresenter(timeout: .milliseconds(10))
        defer { short.dismissAll() }
        var acted = 0
        short.show(.noAccessibility, turn: "a") { acted += 1 }
        XCTAssertNotNil(card(.noAccessibility))
        for _ in 0..<100 where card(.noAccessibility) != nil { try await Task.sleep(for: .milliseconds(10)) }
        XCTAssertNil(card(.noAccessibility))
        short.show(.noAccessibility, turn: "a") { acted += 1 }
        XCTAssertNil(card(.noAccessibility))
        XCTAssertEqual(acted, 0)
    }

    func testNothingIsClippedAndTheTextIsReadableInBothAppearances() throws {
        _ = NSApplication.shared
        defer { presenter.dismissAll() }
        for notice in [BlockedNotice.extensionOff, .extensionEnable, .extensionEnableFailed, .noAccessibility] {
            presenter.show(notice, turn: nil)
            let window = try XCTUnwrap(card(notice))
            let content = try XCTUnwrap(window.contentView)
            content.layoutSubtreeIfNeeded()
            let labels = views(content).compactMap { $0 as? NSTextField }
                .filter { !$0.isHiddenOrHasHiddenAncestor && !$0.stringValue.isEmpty }
            XCTAssertTrue(labels.contains { $0.stringValue == notice.title })
            XCTAssertTrue(labels.contains { $0.stringValue == notice.text })
            for view in (labels as [NSView]) + buttons(window) {
                let frame = view.convert(view.bounds, to: content)
                XCTAssertTrue(content.bounds.insetBy(dx: -0.5, dy: -0.5).contains(frame), "\(notice.id): \(frame)")
            }
            for label in labels {
                let needed = try XCTUnwrap(label.cell).cellSize(forBounds: NSRect(x: 0, y: 0, width: label.bounds.width, height: 10_000))
                XCTAssertLessThanOrEqual(needed.height, label.bounds.height + 0.5, label.stringValue)
                for name in [NSAppearance.Name.aqua, .darkAqua] {
                    XCTAssertGreaterThanOrEqual(try contrast(label.textColor ?? .labelColor, in: name), 4.5, "\(name.rawValue)")
                }
            }
            presenter.dismissAll()
        }
    }

    /// WCAG contrast of a text colour over the window background.
    private func contrast(_ text: NSColor, in name: NSAppearance.Name) throws -> CGFloat {
        var colors: (NSColor?, NSColor?) = (nil, nil)
        try XCTUnwrap(NSAppearance(named: name)).performAsCurrentDrawingAppearance {
            colors = (text.usingColorSpace(.sRGB), NSColor.windowBackgroundColor.usingColorSpace(.sRGB))
        }
        let front = try XCTUnwrap(colors.0), back = try XCTUnwrap(colors.1)
        func luminance(_ parts: [CGFloat]) -> CGFloat {
            let linear = parts.map { $0 <= 0.04045 ? $0 / 12.92 : pow(($0 + 0.055) / 1.055, 2.4) }
            return 0.2126 * linear[0] + 0.7152 * linear[1] + 0.0722 * linear[2]
        }
        let below = [back.redComponent, back.greenComponent, back.blueComponent]
        let above = zip([front.redComponent, front.greenComponent, front.blueComponent], below)
            .map { $0 * front.alphaComponent + $1 * (1 - front.alphaComponent) }
        let one = luminance(above), other = luminance(below)
        return (max(one, other) + 0.05) / (min(one, other) + 0.05)
    }
}
