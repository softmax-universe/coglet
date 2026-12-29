import AppKit
import SoftmaxCore
import SwiftUI
import WebKit
import XCTest
@testable import Softmax

/// Failed web and image surfaces follow Text size and Appearance at the minimum window size.
@MainActor
final class SurfaceFailureViewTests: XCTestCase {
    private typealias Controls = SurfaceFailureControls.Controls
    private let size = NSSize(width: 320, height: 240)

    func testFailedImageAndWebSurfacesFollowTextSizeAndAppearance() throws {
        let defaults = UserDefaults.standard
        let saved = ["textScale", "appearance"].map { ($0, defaults.object(forKey: $0)) }
        defer { for (key, value) in saved { defaults.set(value, forKey: key) } }

        let missing = FileManager.default.temporaryDirectory.appendingPathComponent("\(UUID().uuidString).png")
        let policy = DisplayURLPolicy(allowedFolders: [FileManager.default.temporaryDirectory])
        let surfaces: [(source: String, message: String, view: AnyView)] = [
            ("image", "Unable to load image", AnyView(ImageSurfaceView(url: missing, policy: policy))),
            // A loopback port nothing listens on: the load fails and no request leaves the Mac.
            ("web", "Unable to load page from 127.0.0.1",
             AnyView(WebSurfaceView(url: URL(string: "http://127.0.0.1:59999/")!, policy: policy))),
        ]
        for surface in surfaces {
            for appearance in ["Light", "Dark"] {
                var messageHeights: [CGFloat] = []
                var buttonHeights: [CGFloat] = []
                for scale in [1.0, 1.6] {
                    let label = "\(surface.source) \(appearance) \(scale)"
                    defaults.set(scale, forKey: "textScale")
                    defaults.set(appearance, forKey: "appearance")
                    // The window takes the other appearance, as a system that disagrees with the app would.
                    try hosted(surface.view, windowAppearance: appearance == "Dark" ? .aqua : .darkAqua) { window, controls in
                        XCTAssertEqual(window.appearance?.name, appearance == "Dark" ? .aqua : .darkAqua,
                                       "\(label): the window, and so a web page, is left alone")
                        XCTAssertEqual(controls.message.stringValue, surface.message, label)
                        XCTAssertEqual(controls.message.accessibilityIdentifier(),
                                       surface.source == "web" ? "webFailureMessage" : "image.failure", label)
                        XCTAssertEqual(controls.button.accessibilityIdentifier(),
                                       surface.source == "web" ? "webFailureRetry" : "image.try-again", label)
                        let expected = SoftmaxDesignTokens.fontBody * CGFloat(scale)
                        XCTAssertEqual(try XCTUnwrap(controls.message.font).pointSize, expected, accuracy: 0.01, label)
                        XCTAssertEqual(try XCTUnwrap(controls.button.font).pointSize, expected, accuracy: 0.01, label)
                        try assertFits(controls, label: label)
                        // A short message needs no scrolling.
                        XCTAssertLessThanOrEqual(controls.message.frame.height, controls.scroll.frame.height + 0.5, label)
                        try assertContrast(controls, dark: appearance == "Dark", label: label)
                        messageHeights.append(controls.message.frame.height)
                        buttonHeights.append(controls.button.frame.height)
                    }
                }
                XCTAssertGreaterThan(messageHeights[1], messageHeights[0], "\(surface.source) \(appearance)")
                XCTAssertGreaterThan(buttonHeights[1], buttonHeights[0], "\(surface.source) \(appearance)")
            }
        }
    }

    func testLongHostWrapsAndKeepsTryAgainInside() throws {
        let defaults = UserDefaults.standard
        let saved = ["textScale", "appearance"].map { ($0, defaults.object(forKey: $0)) }
        defer { for (key, value) in saved { defaults.set(value, forKey: key) } }
        let host = String(repeating: "averylongunbrokenlabel", count: 2) + "."
            + String(repeating: "another-long-label.", count: 8) + "example.com"
        let message = "Unable to load page from \(host)"
        var retries = 0

        for appearance in ["Light", "Dark"] {
            for scale in [1.0, 1.6] {
                let label = "long host \(appearance) \(scale)"
                defaults.set(scale, forKey: "textScale")
                defaults.set(appearance, forKey: "appearance")
                let view = AnyView(SurfaceFailureView(source: "web", message: message) { retries += 1 })
                try hosted(view, windowAppearance: .aqua) { _, controls in
                    try assertFits(controls, label: label)
                    let font = try XCTUnwrap(controls.message.font)
                    let line = NSLayoutManager().defaultLineHeight(for: font)
                    XCTAssertGreaterThan(controls.message.frame.height, line * 3, "\(label): must wrap")
                    let needed = (message as NSString).boundingRect(
                        with: NSSize(width: controls.message.frame.width - 4, height: .greatestFiniteMagnitude),
                        options: [.usesLineFragmentOrigin, .usesFontLeading], attributes: [.font: font]).height
                    XCTAssertGreaterThanOrEqual(controls.message.frame.height + line / 2, needed, "\(label): cut")
                    // What does not fit is reached by scrolling, from the first line.
                    XCTAssertEqual(controls.scroll.contentView.bounds.minY, 0, accuracy: 0.5, label)
                    XCTAssertGreaterThanOrEqual(controls.scroll.frame.height, line, label)
                    try assertContrast(controls, dark: appearance == "Dark", label: label)
                    controls.button.performClick(nil)
                }
            }
        }
        XCTAssertEqual(retries, 4)
    }

    private func hosted(_ view: AnyView, windowAppearance: NSAppearance.Name,
                        check: (NSWindow, Controls) throws -> Void) throws {
        let host = NSHostingView(rootView: view)
        host.sizingOptions = []
        let window = NSWindow(contentRect: NSRect(origin: .zero, size: size),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.appearance = NSAppearance(named: windowAppearance)
        window.contentView = host
        window.setContentSize(size)
        defer { window.contentView = nil; window.close() }
        window.orderBack(nil)
        let deadline = Date(timeIntervalSinceNow: 10)
        while find(in: host) == nil, Date() < deadline {
            RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.02))
        }
        let controls = try XCTUnwrap(find(in: host))
        host.layoutSubtreeIfNeeded()
        controls.layoutSubtreeIfNeeded()
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.1))
        window.display()
        // A web surface's bar takes its height from the top; nothing else does.
        XCTAssertEqual(controls.bounds.size, NSSize(width: size.width, height: size.height - barHeight(in: host)))
        try check(window, controls)
    }

    private func assertFits(_ controls: Controls, label: String) throws {
        let inside = controls.bounds.insetBy(dx: 15.5, dy: 15.5)
        let button = controls.button.frame
        XCTAssertTrue(inside.contains(button), "\(label): \(button)")
        XCTAssertTrue(inside.contains(controls.scroll.frame), "\(label): \(controls.scroll.frame)")
        XCTAssertFalse(controls.scroll.frame.intersects(button), label)
        XCTAssertLessThanOrEqual(controls.message.frame.width, controls.scroll.frame.width + 0.5, label)
        let title = try XCTUnwrap(controls.button.cell).cellSize
        XCTAssertGreaterThanOrEqual(button.width + 0.5, title.width, label)
        XCTAssertGreaterThanOrEqual(button.height + 0.5, title.height, label)
    }

    /// One pixel per point, whatever the display of the host.
    private func assertContrast(_ controls: Controls, dark: Bool, label: String) throws {
        let size = controls.bounds.size
        let bitmap = try XCTUnwrap(NSBitmapImageRep(
            bitmapDataPlanes: nil, pixelsWide: Int(size.width), pixelsHigh: Int(size.height),
            bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
            colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0))
        bitmap.size = size
        controls.cacheDisplay(in: controls.bounds, to: bitmap)
        let background = try luminance(bitmap, NSPoint(x: 8, y: 8))
        XCTAssertEqual(background < 0.5, dark, label)
        XCTAssertGreaterThanOrEqual(try contrast(bitmap, in: controls.scroll.frame, against: background), 4.5, label)
        let button = controls.button.frame
        // Inside the bezel, left of the title.
        let bezel = try luminance(bitmap, NSPoint(x: button.minX + 9, y: button.midY))
        XCTAssertGreaterThanOrEqual(
            try contrast(bitmap, in: button.insetBy(dx: 12, dy: 6), against: bezel), 4.5, label)
    }

    /// `point` is in the unflipped coordinates of the drawn view; bitmap rows count from the top.
    private func luminance(_ bitmap: NSBitmapImageRep, _ point: NSPoint) throws -> Double {
        let color = try XCTUnwrap(bitmap.colorAt(x: Int(point.x), y: Int(bitmap.size.height - point.y))?.usingColorSpace(.sRGB))
        func linear(_ value: CGFloat) -> Double {
            value <= 0.04045 ? Double(value) / 12.92 : pow((Double(value) + 0.055) / 1.055, 2.4)
        }
        return 0.2126 * linear(color.redComponent) + 0.7152 * linear(color.greenComponent)
            + 0.0722 * linear(color.blueComponent)
    }

    private func contrast(_ bitmap: NSBitmapImageRep, in rect: NSRect, against background: Double) throws -> Double {
        var best = 1.0
        for y in stride(from: rect.minY.rounded(.up), to: rect.maxY, by: 1) {
            for x in stride(from: rect.minX.rounded(.up), to: rect.maxX, by: 1) {
                let pixel = try luminance(bitmap, NSPoint(x: x, y: y))
                best = max(best, (max(pixel, background) + 0.05) / (min(pixel, background) + 0.05))
            }
        }
        return best
    }

    private func barHeight(in view: NSView) -> CGFloat {
        if view is WebSurfaceBarControls.Bar { return view.frame.height }
        return view.subviews.map { barHeight(in: $0) }.max() ?? 0
    }

    private func find(in view: NSView) -> Controls? {
        (view as? Controls) ?? view.subviews.lazy.compactMap { self.find(in: $0) }.first
    }
}
