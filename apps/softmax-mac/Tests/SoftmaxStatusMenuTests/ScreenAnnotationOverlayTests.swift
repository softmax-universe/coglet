import AppKit
import SoftmaxCore
import XCTest
@testable import Softmax

@MainActor final class ScreenAnnotationOverlayTests: XCTestCase {
    private final class Escape: OverlayEscapeKeyMonitor {
        var onEscape: (@MainActor () -> Bool)?
        func start(onEscape: @escaping @MainActor () -> Bool) { self.onEscape = onEscape }
        func stop() { onEscape = nil }
    }

    /// A primary display and a second one to its left, in AppKit coordinates.
    private let displays = [CGRect(x: 0, y: 0, width: 1440, height: 900),
                            CGRect(x: -1280, y: 100, width: 1280, height: 720)]

    private func batch(x: Double = 100, ttl: Double? = nil) -> ScreenAnnotations {
        ScreenAnnotations(marks: [.init(kind: .callout, frame: .init(x: x, y: 50, width: 80, height: 40),
                                        label: "Save")], ttl: ttl)
    }

    func testTopLeftPointsMapToEachDisplayAndFollowTheTargetWindow() {
        let frame = ScreenAnnotations.Frame(x: 10, y: 20, width: 100, height: 50)
        let global = ScreenAnnotationCanvas.globalFrame(frame, target: nil, primaryTop: 900)
        XCTAssertEqual(global, CGRect(x: 10, y: 830, width: 100, height: 50))
        let window = ScreenAnnotations.Frame(x: -1000, y: 200, width: 600, height: 400)
        let canvas = ScreenAnnotationCanvas(
            batch: ScreenAnnotations(marks: [.init(kind: .highlight, frame: frame)], targetFrame: window),
            screenFrame: displays[1], primaryTop: 900, textScale: 1)
        // Global (-990, 630) on a display whose origin is (-1280, 100).
        XCTAssertEqual(canvas.localFrame(canvas.batch.marks[0]), CGRect(x: 290, y: 530, width: 100, height: 50))
    }

    func testArrowRunsFromItsTailToTheOppositeCorner() {
        let rect = CGRect(x: 10, y: 20, width: 30, height: 40)
        let (start, tip) = ScreenAnnotationCanvas.arrowEnds(rect, tail: .topRight)
        XCTAssertEqual(start, CGPoint(x: 40, y: 60))
        XCTAssertEqual(tip, CGPoint(x: 10, y: 20))
    }

    func testOnlyCalloutsAreNumbered() {
        let frame = ScreenAnnotations.Frame(x: 0, y: 0, width: 1, height: 1)
        let texts = ScreenAnnotationCanvas.badgeTexts([
            .init(kind: .highlight, frame: frame), .init(kind: .callout, frame: frame),
            .init(kind: .circle, frame: frame, label: "Menu"), .init(kind: .callout, frame: frame, label: "Save")])
        XCTAssertEqual(texts, [nil, "1", "Menu", "2 · Save"])
    }

    func testBadgesWrapAndStayOnTheDisplayAtEveryTextSize() {
        let bounds = CGRect(x: 4, y: 4, width: 792, height: 592)
        let marks = [CGRect(x: -20, y: -20, width: 40, height: 40), CGRect(x: 780, y: 580, width: 40, height: 40),
                     CGRect(x: 300, y: 300, width: 40, height: 40)]
        for scale in [1.0, 1.3, 1.6] {
            for mark in marks {
                let text = String(repeating: "Long label ", count: 8)
                let (frame, font) = ScreenAnnotationCanvas.badge(text: text, mark: mark, bounds: bounds, scale: scale)
                XCTAssertEqual(font.pointSize, 14 * scale, accuracy: 0.01)
                XCTAssertTrue(bounds.contains(frame), "\(frame) at \(scale)")
                let needed = (text as NSString).boundingRect(
                    with: CGSize(width: frame.width - 20, height: .greatestFiniteMagnitude),
                    options: [.usesLineFragmentOrigin, .usesFontLeading], attributes: [.font: font])
                XCTAssertGreaterThanOrEqual(frame.height - 16, needed.height, "clipped at \(scale)")
            }
        }
    }

    func testPanelsAreClickThroughNeverKeyAndExcludedFromCapture() throws {
        let overlay = ScreenAnnotationOverlay(screens: { self.displays }, escape: Escape())
        var visible: [Bool] = []
        overlay.onVisibilityChanged = { visible.append($0) }
        XCTAssertEqual(overlay.show(batch()), 1)
        XCTAssertEqual(overlay.panels.count, 2)
        let excluded = SoftmaxWindowExclusionRegistry.shared.currentExcludedWindowNumbers(includeApplicationWindows: false)
        for (panel, display) in zip(overlay.panels, displays) {
            XCTAssertTrue(panel.ignoresMouseEvents)
            XCTAssertTrue(panel.styleMask.contains(.nonactivatingPanel))
            XCTAssertFalse(panel.canBecomeKey)
            XCTAssertFalse(panel.canBecomeMain)
            XCTAssertFalse(panel.isOpaque)
            XCTAssertEqual(panel.frame, display)
            XCTAssertTrue(excluded.contains(panel.windowNumber))
        }
        overlay.clear(); overlay.clear()
        XCTAssertTrue(overlay.panels.isEmpty)
        XCTAssertEqual(visible, [true, false])
    }

    func testEscapeDismissesAndOffScreenMarksShowNothing() throws {
        let escape = Escape()
        let overlay = ScreenAnnotationOverlay(screens: { self.displays }, escape: escape)
        XCTAssertEqual(overlay.show(batch(x: 5000)), 0)
        XCTAssertTrue(overlay.panels.isEmpty)
        XCTAssertNil(escape.onEscape)
        XCTAssertEqual(overlay.show(batch()), 1)
        let press = try XCTUnwrap(escape.onEscape)
        XCTAssertTrue(press())
        XCTAssertTrue(overlay.panels.isEmpty)
        XCTAssertFalse(press(), "nothing left to dismiss")
    }

    func testLocalEscapeDismissesAnnotationsAndExistingOverlayInEitherStartOrder() throws {
        let event = try XCTUnwrap(NSEvent.keyEvent(
            with: .keyDown, location: .zero, modifierFlags: [], timestamp: 0,
            windowNumber: 0, context: nil, characters: "\u{1b}",
            charactersIgnoringModifiers: "\u{1b}", isARepeat: false, keyCode: 53))
        for annotationsFirst in [true, false] {
            let dispatcher = OverlayEscapeDispatcher()
            let annotations = ScreenAnnotationOverlay(screens: { self.displays },
                escape: AppKitOverlayEscapeKeyMonitor(dispatcher: dispatcher))
            let existing = OverlayAdapter(escapeMonitor: AppKitOverlayEscapeKeyMonitor(dispatcher: dispatcher))
            defer { annotations.clear(); existing.shutdown() }
            let display = try XCTUnwrap(existing.windowManager.activeDisplays.first)
            let card = try OverlayCardPayload(id: "escape-card", displayID: display.displayID,
                xMilli: 2000, yMilli: 2000, title: "Hint", markdown: "Look here", pinnable: true)
            if annotationsFirst { annotations.show(batch()) }
            try existing.card(card, owner: "escape-test")
            if !annotationsFirst { annotations.show(batch()) }
            XCTAssertTrue(existing.isVisible)
            XCTAssertFalse(annotations.panels.isEmpty)

            // Exercise the same fan-out path as the real consuming AppKit local monitor.
            XCTAssertNil(dispatcher.handleLocalEvent(event))
            XCTAssertTrue(annotations.panels.isEmpty)
            XCTAssertFalse(existing.isVisible)
            XCTAssertFalse(existing.windowManager.hasVisiblePanels)
            XCTAssertTrue(dispatcher.handleLocalEvent(event) === event, "unhandled Escape passes through")
        }
    }

    func testMarksExpire() async throws {
        let overlay = ScreenAnnotationOverlay(screens: { self.displays }, escape: Escape())
        let gone = expectation(description: "expired")
        overlay.onVisibilityChanged = { if !$0 { gone.fulfill() } }
        overlay.show(batch(ttl: 1))
        await fulfillment(of: [gone], timeout: 5)
        XCTAssertTrue(overlay.panels.isEmpty)
    }

    func testReplacementInvalidatesOldExpiryAndDisplayChangesDismiss() async throws {
        let overlay = ScreenAnnotationOverlay(screens: { self.displays }, escape: Escape())
        overlay.show(batch(ttl: 1))
        let old = overlay.panels
        overlay.show(batch(ttl: 10))
        XCTAssertTrue(old.allSatisfy { $0.contentView == nil && !$0.isVisible })
        try await Task.sleep(for: .seconds(1.2))
        XCTAssertFalse(overlay.panels.isEmpty, "previous batch's expiry must not clear the replacement")
        let gone = expectation(description: "display change clears marks")
        overlay.onVisibilityChanged = { if !$0 { gone.fulfill() } }
        NotificationCenter.default.post(name: NSApplication.didChangeScreenParametersNotification, object: nil)
        await fulfillment(of: [gone], timeout: 2)
        XCTAssertTrue(overlay.panels.isEmpty)
    }

    func testBadgeContrastIsWCAGAAAInBothAppearances() throws {
        func luminance(_ color: NSColor) throws -> Double {
            let rgb = try XCTUnwrap(color.usingColorSpace(.sRGB))
            func linear(_ component: CGFloat) -> Double {
                let c = Double(component)
                return c <= 0.04045 ? c / 12.92 : pow((c + 0.055) / 1.055, 2.4)
            }
            return 0.2126 * linear(rgb.redComponent) + 0.7152 * linear(rgb.greenComponent) + 0.0722 * linear(rgb.blueComponent)
        }
        for name in [NSAppearance.Name.aqua, .darkAqua] {
            let appearance = try XCTUnwrap(NSAppearance(named: name))
            let foreground = try luminance(ScreenAnnotationCanvas.badgeForeground)
            let background = try luminance(ScreenAnnotationCanvas.badgeBackground)
            appearance.performAsCurrentDrawingAppearance {
                XCTAssertGreaterThanOrEqual((foreground + 0.05) / (background + 0.05), 7)
                XCTAssertEqual(ScreenAnnotationCanvas.badgeBackground.alphaComponent, 1)
            }
        }
    }
}
