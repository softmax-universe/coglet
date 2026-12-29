import AppKit
import XCTest
@testable import Softmax

/// Overlay cards as the store mounts them: app theme, Text size, Appearance, size and clipping.
@MainActor
final class OverlayCardLayoutTests: XCTestCase {
    private let suite = "softmax.tests.overlay-card"
    /// XCTest makes one instance per test, so each test starts from an empty domain.
    private lazy var defaults: UserDefaults = {
        let defaults = UserDefaults(suiteName: suite)!
        defaults.removePersistentDomain(forName: suite)
        return defaults
    }()
    private let longTitle = String(String(repeating: "Quarterly planning review ", count: 6).prefix(128))

    private func longActions() throws -> [OverlayCardActionButton] {
        try (1...4).map { index in
            let label = String(repeating: "Apply change \(index) to every matching document ", count: 4).prefix(128)
            return try OverlayCardActionButton(actionID: "act-\(index)", label: String(label))
        }
    }

    func testLongTitleAndFourLongButtonsStayInsideTheCardAtBothTextSizes() throws {
        var sizes: [CGSize] = []
        for scale: CGFloat in [1.0, 1.6] {
            defaults.set(Double(scale), forKey: "textScale")
            let actions = try longActions()
            try shown(title: longTitle, actions: actions, display: CGSize(width: 1600, height: 1000)) { card, host, frames in
                sizes.append(card.effectiveFrame.size)
                let bounds = CGRect(origin: .zero, size: card.effectiveFrame.size)
                let title = try XCTUnwrap(frames[.title])
                XCTAssertTrue(bounds.contains(title), "title at \(scale)")
                // The whole title is laid out, on at most two lines.
                let font = NSFont.systemFont(ofSize: SoftmaxDesignTokens.fontBody * scale, weight: .semibold)
                let line = NSLayoutManager().defaultLineHeight(for: font)
                let needed = height(longTitle, width: title.width + 1, font: font)
                XCTAssertLessThan(needed, line * 2.5, "title needs a third line at \(scale)")
                XCTAssertGreaterThanOrEqual(title.height + line / 2, needed, "clipped title at \(scale)")

                var previous = title
                for action in actions {
                    let button = try XCTUnwrap(frames[.action(action.actionID)])
                    XCTAssertTrue(bounds.contains(button), "\(action.actionID) at \(scale): \(button) in \(bounds)")
                    XCTAssertFalse(button.intersects(previous), "\(action.actionID) overlaps at \(scale)")
                    let body = NSFont.systemFont(ofSize: SoftmaxDesignTokens.fontBody * scale)
                    // Horizontal padding 10 and vertical padding 5 of the card button.
                    let label = height(action.label, width: button.width - 20, font: body)
                    XCTAssertGreaterThanOrEqual(button.height + 8 * scale, label + 10, "clipped \(action.actionID) at \(scale)")
                    previous = button
                }
            }
        }
        XCTAssertGreaterThan(sizes[1].height, sizes[0].height)
        XCTAssertGreaterThanOrEqual(sizes[1].width, sizes[0].width)
    }

    func testShortButtonsShareOneRow() throws {
        let actions = [try OverlayCardActionButton(actionID: "yes", label: "Apply"),
                       try OverlayCardActionButton(actionID: "no", label: "Skip")]
        try shown(title: "Review", actions: actions, display: CGSize(width: 1600, height: 1000)) { card, _, frames in
            XCTAssertEqual(card.effectiveFrame.size, OverlayCardStore.defaultCardSize)
            let yes = try XCTUnwrap(frames[.action("yes")])
            let no = try XCTUnwrap(frames[.action("no")])
            XCTAssertEqual(yes.minY, no.minY, accuracy: 1)
            XCTAssertGreaterThan(no.minX, yes.maxX)
        }
    }

    func testCardStaysInsideASmallDisplayAtLargestTextSize() throws {
        defaults.set(1.6, forKey: "textScale")
        try shown(title: longTitle, actions: try longActions(), display: CGSize(width: 640, height: 360)) { card, _, _ in
            XCTAssertTrue(CGRect(x: 8, y: 8, width: 624, height: 344).contains(card.effectiveFrame))
        }
    }

    func testSettingsApplyToTheNextCardShown() throws {
        let store = OverlayCardStore()
        store.style = { [defaults] in .softmax(defaults: defaults) }
        let display = OverlayDisplayDescriptor(displayID: 1, frame: CGRect(x: 0, y: 0, width: 1600, height: 1000))
        func show(_ id: String) throws -> OverlayCardState {
            try store.upsertCard(id: id, display: display, anchor: try OverlayMilliPoint(xMilli: 10_000, yMilli: 10_000),
                                 title: "Review", markdown: "Body", pinnable: true, actions: [])
        }
        let first = try show("first")
        defaults.set(1.6, forKey: "textScale")
        store.setPinned(id: "first", pinned: false)
        XCTAssertEqual(store.card(for: "first")?.resolvedFrame, first.resolvedFrame)
        let second = try show("second")
        XCTAssertGreaterThan(second.resolvedFrame.width, first.resolvedFrame.width)
        XCTAssertGreaterThan(second.resolvedFrame.height, first.resolvedFrame.height)
        XCTAssertEqual(second.resolvedFrame.maxX, 1592, accuracy: 0.5)
        XCTAssertEqual(second.resolvedFrame.maxY, 992, accuracy: 0.5)
    }

    func testCardContrastAt1xInLightAndDark() throws {
        for appearance in ["Light", "Dark"] {
            defaults.set(appearance, forKey: "appearance")
            let actions = [try OverlayCardActionButton(actionID: "yes", label: "WWWW MMMM")]
            try shown(title: "WWWW MMMM", markdown: "WWWW MMMM WWWW", actions: actions,
                      display: CGSize(width: 800, height: 600)) { card, host, frames in
                let bitmap = try XCTUnwrap(NSBitmapImageRep(
                    bitmapDataPlanes: nil, pixelsWide: Int(host.bounds.width), pixelsHigh: Int(host.bounds.height),
                    bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
                    colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0))
                bitmap.size = host.bounds.size
                host.cacheDisplay(in: host.bounds, to: bitmap)
                func best(_ area: CGRect, against reference: Double) throws -> Double {
                    var best = 1.0
                    for y in Int(area.minY)..<Int(area.maxY) {
                        for x in Int(area.minX)..<Int(area.maxX) {
                            let pixel = try luminance(bitmap, x: x, y: y)
                            best = max(best, (max(pixel, reference) + 0.05) / (min(pixel, reference) + 0.05))
                        }
                    }
                    return best
                }
                let background = try luminance(bitmap, x: bitmap.pixelsWide - 6, y: bitmap.pixelsHigh / 2)
                XCTAssertEqual(background < 0.5, appearance == "Dark", appearance)
                let title = try XCTUnwrap(frames[.title])
                XCTAssertGreaterThanOrEqual(try best(title, against: background), 4.5, "\(appearance) title")
                let button = try XCTUnwrap(frames[.action("yes")])
                let text = CGRect(x: 14, y: title.maxY + 16, width: card.effectiveFrame.width - 28,
                                  height: button.minY - title.maxY - 26)
                XCTAssertGreaterThanOrEqual(try best(text, against: background), 4.5, "\(appearance) body")
                let fill = try luminance(bitmap, x: Int(button.minX) + 4, y: Int(button.midY))
                XCTAssertGreaterThanOrEqual(try best(button.insetBy(dx: 8, dy: 4), against: fill), 4.5,
                                            "\(appearance) button")
            }
        }
    }

    /// Mounts one card through the store on a canvas in a window, as the overlay panel does.
    private func shown(
        title: String, markdown: String = "Body text", actions: [OverlayCardActionButton], display size: CGSize,
        check: (OverlayCardState, NSView, [OverlayCardElement: CGRect]) throws -> Void
    ) throws {
        var frames: [OverlayCardElement: CGRect] = [:]
        let store = OverlayCardStore()
        store.style = { [defaults] in .softmax(defaults: defaults) }
        store.onElementFrame = { frames[$0] = $1 }
        let display = OverlayDisplayDescriptor(displayID: 1, frame: CGRect(origin: .zero, size: size))
        let canvas = OverlayCanvasView(frame: display.frame)
        let window = NSWindow(contentRect: display.frame, styleMask: [.borderless], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = canvas
        defer { store.clearAll(); window.contentView = nil; window.close() }
        let card = try store.upsertCard(id: "card", display: display, anchor: try OverlayMilliPoint(xMilli: 1000, yMilli: 1000),
                                        title: title, markdown: markdown, pinnable: true, actions: actions, canvas: canvas)
        window.orderBack(nil)
        canvas.layoutSubtreeIfNeeded()
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.3))
        window.display()
        let host = try XCTUnwrap(canvas.subviews.first)
        // The bounds `overlay.state` reports are the ones drawn.
        XCTAssertEqual(host.frame, card.effectiveFrame)
        XCTAssertEqual(card.displayRect(in: display).width, UInt64(host.frame.width.rounded()))
        XCTAssertEqual(card.displayRect(in: display).height, UInt64(host.frame.height.rounded()))
        XCTAssertTrue(display.frame.contains(host.frame))
        try check(card, host, frames)
    }

    private func height(_ text: String, width: CGFloat, font: NSFont) -> CGFloat {
        (text as NSString).boundingRect(
            with: CGSize(width: width, height: .greatestFiniteMagnitude),
            options: [.usesLineFragmentOrigin, .usesFontLeading], attributes: [.font: font]).height
    }

    nonisolated private func luminance(_ bitmap: NSBitmapImageRep, x: Int, y: Int) throws -> Double {
        let color = try XCTUnwrap(bitmap.colorAt(x: x, y: y)?.usingColorSpace(.sRGB))
        func linear(_ value: CGFloat) -> Double {
            value <= 0.04045 ? Double(value) / 12.92 : pow((Double(value) + 0.055) / 1.055, 2.4)
        }
        return 0.2126 * linear(color.redComponent) + 0.7152 * linear(color.greenComponent)
            + 0.0722 * linear(color.blueComponent)
    }
}
