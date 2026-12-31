import AppKit
import SwiftUI
import XCTest
@testable import Softmax

@MainActor
final class OverlayCardDragTests: XCTestCase {
    private func show(_ store: OverlayCardStore, display: OverlayDisplayDescriptor,
                      anchor: Int = 1000, canvas: OverlayCanvasView? = nil) throws -> OverlayCardState {
        try store.upsertCard(id: "card", display: display,
                             anchor: OverlayMilliPoint(xMilli: anchor, yMilli: anchor),
                             title: "Review the proposed changes", markdown: "Body text",
                             pinnable: true,
                             actions: [OverlayCardActionButton(actionID: "apply", label: "Apply")], canvas: canvas)
    }

    func testLargeAndAccumulatedDragsStayOnOwningDisplay() throws {
        for origin in [CGPoint.zero, CGPoint(x: -1600, y: -900)] {
            let display = OverlayDisplayDescriptor(displayID: 9,
                frame: CGRect(origin: origin, size: CGSize(width: 800, height: 600)))
            let store = OverlayCardStore()
            let first = try show(store, display: display)
            store.moveCard(id: "card", delta: CGSize(width: 12, height: 15))
            XCTAssertEqual(store.card(for: "card")?.dragOffset, CGSize(width: 12, height: 15))
            for delta in [CGSize(width: 1e9, height: 1e9), CGSize(width: -1e9, height: -1e9)] {
                store.moveCard(id: "card", delta: delta)
                let card = try XCTUnwrap(store.card(for: "card"))
                XCTAssertTrue(CGRect(x: 8, y: 8, width: 784, height: 584).contains(card.effectiveFrame))
                let global = card.displayRect(in: display)
                XCTAssertEqual(global.x, Int64((origin.x + card.effectiveFrame.minX).rounded()))
                XCTAssertEqual(global.y, Int64((origin.y + card.effectiveFrame.minY).rounded()))
            }
            // Reversing at an edge moves immediately; no hidden overshoot debt.
            store.moveCard(id: "card", delta: CGSize(width: 2, height: 3))
            XCTAssertEqual(store.card(for: "card")?.effectiveFrame.origin, CGPoint(x: 10, y: 11))
            for _ in 0..<1000 { store.moveCard(id: "card", delta: CGSize(width: 3, height: 2)) }
            let end = try XCTUnwrap(store.card(for: "card"))
            XCTAssertEqual(end.effectiveFrame.maxX, 792, accuracy: 0.01)
            XCTAssertEqual(end.effectiveFrame.maxY, 592, accuracy: 0.01)
            XCTAssertEqual(end.resolvedFrame, first.resolvedFrame)
            for _ in 0..<1000 { store.moveCard(id: "card", delta: CGSize(width: -3, height: -2)) }
            XCTAssertEqual(store.card(for: "card")?.effectiveFrame.origin, CGPoint(x: 8, y: 8))
        }
    }

    func testReplacementReclampsSameSizedCardAndPreservesPinAndActions() throws {
        let store = OverlayCardStore()
        let display = OverlayDisplayDescriptor(displayID: 1, frame: CGRect(x: 0, y: 0, width: 1200, height: 800))
        let first = try show(store, display: display)
        store.setPinned(id: "card", pinned: false)
        store.moveCard(id: "card", delta: CGSize(width: 100, height: 100))
        let replacement = try show(store, display: display, anchor: 10_000)
        XCTAssertEqual(first.resolvedFrame.size, replacement.resolvedFrame.size)
        XCTAssertEqual(replacement.effectiveFrame.maxX, 1192, accuracy: 0.01)
        XCTAssertEqual(replacement.effectiveFrame.maxY, 792, accuracy: 0.01)
        XCTAssertFalse(replacement.isPinned)
        let smaller = OverlayDisplayDescriptor(displayID: 2, frame: CGRect(x: -800, y: -600, width: 800, height: 600))
        let moved = try show(store, display: smaller)
        XCTAssertTrue(CGRect(x: 8, y: 8, width: 784, height: 584).contains(moved.effectiveFrame))
        store.moveCard(id: "card", delta: CGSize(width: 1e9, height: 1e9))
        XCTAssertEqual(store.card(for: "card")?.effectiveFrame.maxX, 792)
        var events: [OverlayActionEvent] = []
        store.onAction = { events.append($0) }
        try store.triggerAction(cardID: "card", actionID: "apply")
        XCTAssertEqual(events, [OverlayActionEvent(id: "card", actionID: "apply")])
    }

    func testDraggedHostedControlsAndContrastAtEveryTextSizeAndAppearance() throws {
        let suite = "softmax.tests.overlay-card-drag"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        for scale in [1.0, 1.3, 1.6] {
            for appearance in ["Light", "Dark"] {
                defaults.set(scale, forKey: "textScale")
                defaults.set(appearance, forKey: "appearance")
                let store = OverlayCardStore()
                store.style = { .softmax(defaults: defaults) }
                var frames: [OverlayCardElement: CGRect] = [:]
                store.onElementFrame = { frames[$0] = $1 }
                let display = OverlayDisplayDescriptor(displayID: 2, frame: CGRect(x: -800, y: -600, width: 800, height: 600))
                let canvas = OverlayCanvasView(frame: CGRect(origin: .zero, size: display.frame.size))
                let window = NSWindow(contentRect: canvas.frame, styleMask: [.borderless], backing: .buffered, defer: false)
                window.isReleasedWhenClosed = false
                window.contentView = canvas
                defer { store.clearAll(); window.contentView = nil; window.close() }
                _ = try show(store, display: display, canvas: canvas)
                window.orderBack(nil)
                canvas.layoutSubtreeIfNeeded()
                RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.3))
                let host = try XCTUnwrap(canvas.subviews.first as? NSHostingView<OverlayCardView>)
                for delta in [CGSize(width: 1e6, height: -1e6), CGSize(width: -1e6, height: 1e6)] {
                    store.moveCard(id: "card", delta: delta)
                    window.display()
                    XCTAssertEqual(host.frame, store.card(for: "card")?.effectiveFrame)
                    XCTAssertTrue(canvas.bounds.insetBy(dx: 8, dy: 8).contains(host.frame))
                    for element: OverlayCardElement in [.title, .pin, .dismiss, .action("apply")] {
                        let local = try XCTUnwrap(frames[element])
                        XCTAssertGreaterThan(local.width, 0)
                        XCTAssertGreaterThan(local.height, 0)
                        XCTAssertTrue(host.bounds.contains(local), "\(element), \(scale), \(appearance)")
                        // SwiftUI geometry is top-down; convert to the host's coordinates for hit testing.
                        let point = CGPoint(x: local.midX, y: host.isFlipped ? local.midY : host.bounds.height - local.midY)
                        // NSView.hitTest takes a point in the receiver's superview,
                        // not its bounds. The canvas is flipped but the window's
                        // content-view parent need not be, so convert through AppKit.
                        let parent = try XCTUnwrap(canvas.superview)
                        let hitPoint = host.convert(point, to: parent)
                        let hit = try XCTUnwrap(canvas.hitTest(hitPoint), "\(element), \(scale), \(appearance)")
                        XCTAssertTrue(hit === host || hit.isDescendant(of: host))
                    }
                    try assertHeaderContrast(host, frames: frames, dark: appearance == "Dark")
                }
                var closed: [String] = []
                var actions: [OverlayActionEvent] = []
                store.onUserClose = { closed.append($0) }
                store.onAction = { actions.append($0) }
                host.rootView.onTogglePin()
                XCTAssertFalse(try XCTUnwrap(store.card(for: "card")).isPinned)
                host.rootView.onButtonClick("apply")
                host.rootView.onClose()
                XCTAssertEqual(actions, [OverlayActionEvent(id: "card", actionID: "apply")])
                XCTAssertEqual(closed, ["card"])
            }
        }
    }

    private func assertHeaderContrast(_ host: NSView, frames: [OverlayCardElement: CGRect], dark: Bool) throws {
        let bitmap = try XCTUnwrap(NSBitmapImageRep(bitmapDataPlanes: nil,
            pixelsWide: Int(host.bounds.width), pixelsHigh: Int(host.bounds.height),
            bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
            colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0))
        bitmap.size = host.bounds.size // Exactly one pixel per point, even on Retina.
        host.cacheDisplay(in: host.bounds, to: bitmap)
        func luminance(_ x: Int, _ y: Int) throws -> Double {
            let color = try XCTUnwrap(bitmap.colorAt(x: x, y: y)?.usingColorSpace(.sRGB))
            func linear(_ v: CGFloat) -> Double {
                v <= 0.04045 ? Double(v) / 12.92 : pow((Double(v) + 0.055) / 1.055, 2.4)
            }
            return 0.2126 * linear(color.redComponent) + 0.7152 * linear(color.greenComponent) + 0.0722 * linear(color.blueComponent)
        }
        let background = try luminance(bitmap.pixelsWide - 6, bitmap.pixelsHigh / 2)
        XCTAssertEqual(background < 0.5, dark)
        for element: OverlayCardElement in [.title, .pin, .dismiss] {
            let area = try XCTUnwrap(frames[element])
            var best = 1.0
            for y in Int(area.minY)..<Int(area.maxY) {
                for x in Int(area.minX)..<Int(area.maxX) {
                    let ink = try luminance(x, y)
                    best = max(best, (max(ink, background) + 0.05) / (min(ink, background) + 0.05))
                }
            }
            XCTAssertGreaterThanOrEqual(best, element == .title ? 4.5 : 3, "\(element)")
        }
    }
}
