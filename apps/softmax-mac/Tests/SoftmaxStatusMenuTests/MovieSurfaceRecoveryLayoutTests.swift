import AppKit
import AVKit
import SoftmaxCore
import SwiftUI
import XCTest
@testable import Softmax

/// The failed-video view at the person's Text size. Retry fencing and close-time release are
/// covered by `DisplayLoadFailureTests`.
@MainActor
final class MovieSurfaceRecoveryLayoutTests: XCTestCase {
    private let scales = [1.0, 1.3, 1.6] // Standard, Large, Largest
    private let minimumSize = NSSize(width: 320, height: 240)
    private let defaultSize = NSSize(width: 960, height: 640)
    private let margin = SoftmaxDesignTokens.spacing[3]
    private let spacing = SoftmaxDesignTokens.spacing[2]
    private let shortName = "clip.mp4"
    private let longName = String(repeating: "quarterlyreviewrecording", count: 9) + ".mp4"

    func testRecoveryGeometryAndContrastInEveryAppearance() async throws {
        let suite = "MovieSurfaceRecoveryLayoutTests." + UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let appearances: [NSAppearance.Name] = [.aqua, .darkAqua, .accessibilityHighContrastAqua,
                                                .accessibilityHighContrastDarkAqua]
        for name in [shortName, longName] {
            let session = try await failedSession(named: name)
            defer { session.stopAndRelease() }
            let message = try XCTUnwrap(session.failure)
            for appearance in appearances {
                for size in [minimumSize, defaultSize] {
                    var heights: [CGFloat] = []
                    for scale in scales {
                        let label = "\(name.count) \(appearance.rawValue) \(size) \(scale)"
                        defaults.set(scale, forKey: "textScale")
                        heights.append(try await check(session, message: message, defaults: defaults, size: size,
                                                       appearance: appearance, scale: scale, label: label))
                    }
                    XCTAssertGreaterThan(heights[1], heights[0], "\(appearance.rawValue) \(size)")
                    XCTAssertGreaterThan(heights[2], heights[1], "\(appearance.rawValue) \(size)")
                }
            }
        }
    }

    /// The real surface window: no `SoftmaxWindowRoot`, standard defaults, already open.
    func testOpenFailedWindowFollowsATextSizeChange() async throws {
        let defaults = UserDefaults.standard
        let saved = defaults.object(forKey: "textScale")
        defer { defaults.set(saved, forKey: "textScale") }
        defaults.set(1.0, forKey: "textScale")
        let surface = try XCTUnwrap(AppKitDisplaySurfaceHost()
            .makeWindow(id: UUID(), content: .movie(missingFile(longName)), title: "Surface", onClosed: { _ in })
            as? AppKitDisplaySurfaceWindow)
        defer { surface.close() }
        let window = try XCTUnwrap(surface.window)
        window.setContentSize(minimumSize)
        let root = try XCTUnwrap(window.contentView)
        // The scroll view exists only once the failure is shown.
        try await wait("failure") { self.scrollView(in: root)?.documentView != nil }
        try await Task.sleep(for: .milliseconds(200))
        let standard = try XCTUnwrap(scrollView(in: root)?.documentView).frame.height
        defaults.set(1.6, forKey: "textScale")
        try await wait("Largest layout") {
            (self.scrollView(in: root)?.documentView?.frame.height ?? 0) > standard + 20
        }
        defaults.set(1.0, forKey: "textScale")
        try await wait("Standard layout") {
            abs((self.scrollView(in: root)?.documentView?.frame.height ?? 0) - standard) < 1
        }
    }

    /// Mounts the view, checks geometry and 1x contrast, and returns the message height.
    private func check(_ session: MoviePlayerSession, message: String, defaults: UserDefaults, size: NSSize,
                       appearance: NSAppearance.Name, scale: Double, label: String) async throws -> CGFloat {
        var frames: [MovieRecoveryElement: CGRect] = [:]
        let host = NSHostingView(rootView: MovieSurfaceView(session: session, defaults: defaults,
                                                            onRecoveryFrame: { frames[$0] = $1 }))
        host.sizingOptions = []
        let window = NSWindow(contentRect: NSRect(origin: .zero, size: size),
                              styleMask: [.borderless], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.appearance = NSAppearance(named: appearance)
        window.contentView = host
        defer { window.contentView = nil; window.close() }
        host.frame = NSRect(origin: .zero, size: size)
        window.orderBack(nil)
        host.layoutSubtreeIfNeeded()
        try await wait(label) { frames.count == 3 }
        try await Task.sleep(for: .milliseconds(100))
        window.display()

        let content = try XCTUnwrap(frames[.content], label)
        let text = try XCTUnwrap(frames[.message], label)
        let button = try XCTUnwrap(frames[.retry], label)
        // The clip view, not the window: an always-shown scroller takes some width.
        let scroll = try XCTUnwrap(scrollView(in: host), label)
        let document = try XCTUnwrap(scroll.documentView, label)
        XCTAssertEqual(content.width, scroll.contentView.bounds.width, accuracy: 0.5, label)
        for frame in [text, button] {
            XCTAssertGreaterThanOrEqual(frame.minX, content.minX + margin - 0.5, label)
            XCTAssertLessThanOrEqual(frame.maxX, content.maxX - margin + 0.5, label)
            XCTAssertGreaterThanOrEqual(frame.minY, content.minY + margin - 0.5, label)
            XCTAssertLessThanOrEqual(frame.maxY, content.maxY - margin + 0.5, label)
        }
        XCTAssertGreaterThanOrEqual(button.minY, text.maxY + spacing - 0.5, label)

        let font = NSFont.systemFont(ofSize: SoftmaxDesignTokens.fontBody * scale)
        let line = NSLayoutManager().defaultLineHeight(for: font)
        let needed = (message as NSString).boundingRect(
            with: NSSize(width: content.width - 2 * margin, height: .greatestFiniteMagnitude),
            options: [.usesLineFragmentOrigin, .usesFontLeading], attributes: [.font: font]).height
        // Half a line of tolerance for AppKit/SwiftUI line metrics; a lost line still fails.
        XCTAssertGreaterThanOrEqual(text.height + line / 2, needed, "\(label): clipped message")
        XCTAssertGreaterThanOrEqual(button.height, line, "\(label): clipped button")

        XCTAssertEqual(document.frame.height, content.height, accuracy: 1, label)
        if size == defaultSize || message.hasSuffix(shortName) {
            XCTAssertEqual(content.height, size.height, accuracy: 1, "\(label): needless scrolling")
        } else if scale == 1.6 {
            XCTAssertGreaterThan(content.height, size.height, "\(label): the fixture must scroll")
        }

        let top = try bitmap(of: host)
        // The margin is the black canvas.
        let background = try luminance(top, x: 4, y: 4)
        XCTAssertLessThan(background, 0.01, label)
        let visibleText = text.intersection(host.bounds)
        XCTAssertGreaterThanOrEqual(try bestContrast(top, in: visibleText, against: background), 4.5,
                                    "\(label): message")

        // Scroll to the end, where Try again must be drawn above the bottom margin.
        let end = max(0, document.frame.height - scroll.contentView.bounds.height)
        scroll.contentView.scroll(to: NSPoint(x: 0, y: document.isFlipped ? end : 0))
        scroll.reflectScrolledClipView(scroll.contentView)
        try await Task.sleep(for: .milliseconds(100))
        window.display()
        let bottom = try bitmap(of: host)
        let shown = button.offsetBy(dx: 0, dy: -end)
        XCTAssertTrue(host.bounds.insetBy(dx: 0, dy: -0.5).contains(shown), "\(label): \(shown)")
        let fill = try luminance(bottom, x: Int(shown.minX) + 4, y: Int(shown.midY))
        XCTAssertGreaterThanOrEqual((fill + 0.05) / (background + 0.05), 4.5, "\(label): button fill")
        XCTAssertGreaterThanOrEqual(try bestContrast(bottom, in: shown.insetBy(dx: 8, dy: 4), against: fill), 4.5,
                                    "\(label): button title")
        return text.height
    }

    private func missingFile(_ name: String) -> URL {
        FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString).appendingPathComponent(name)
    }

    private func failedSession(named name: String) async throws -> MoviePlayerSession {
        let session = MoviePlayerSession(url: missingFile(name))
        session.play()
        try await wait("item failure") { session.failure != nil }
        return session
    }

    private func wait(_ what: String, until done: () -> Bool) async throws {
        for _ in 0..<250 where !done() { try await Task.sleep(for: .milliseconds(20)) }
        XCTAssertTrue(done(), "timed out: \(what)")
    }

    private func scrollView(in view: NSView) -> NSScrollView? {
        if view is AVPlayerView { return nil } // Only the recovery column's scroll view.
        return (view as? NSScrollView) ?? view.subviews.lazy.compactMap { self.scrollView(in: $0) }.first
    }

    private func bitmap(of host: NSView) throws -> NSBitmapImageRep {
        let bitmap = try XCTUnwrap(NSBitmapImageRep(
            bitmapDataPlanes: nil, pixelsWide: Int(host.bounds.width), pixelsHigh: Int(host.bounds.height),
            bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
            colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0))
        bitmap.size = host.bounds.size
        host.cacheDisplay(in: host.bounds, to: bitmap)
        return bitmap
    }

    private func bestContrast(_ bitmap: NSBitmapImageRep, in area: CGRect, against reference: Double) throws -> Double {
        var best = 1.0
        for y in Int(area.minY)..<Int(area.maxY) {
            for x in Int(area.minX)..<Int(area.maxX) {
                let pixel = try luminance(bitmap, x: x, y: y)
                best = max(best, (max(pixel, reference) + 0.05) / (min(pixel, reference) + 0.05))
            }
        }
        return best
    }

    private func luminance(_ bitmap: NSBitmapImageRep, x: Int, y: Int) throws -> Double {
        let color = try XCTUnwrap(bitmap.colorAt(x: x, y: y)?.usingColorSpace(.sRGB))
        func linear(_ value: CGFloat) -> Double {
            value <= 0.04045 ? Double(value) / 12.92 : pow((Double(value) + 0.055) / 1.055, 2.4)
        }
        return 0.2126 * linear(color.redComponent) + 0.7152 * linear(color.greenComponent)
            + 0.0722 * linear(color.blueComponent)
    }
}
