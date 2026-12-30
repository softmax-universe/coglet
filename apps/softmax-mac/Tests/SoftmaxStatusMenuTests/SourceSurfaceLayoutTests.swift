import AppKit
import SoftmaxCore
import SwiftUI
import XCTest
@testable import Softmax

@MainActor final class SourceSurfaceLayoutTests: XCTestCase {
    func testCodeLogAndDiffFitMinimumWindowAndScaleMonospace() throws {
        let patch = DisplayDiff(text: "@@ -1 +1 @@\n-old\n+new", sideBySide: true, review: true)
        var log = DisplayLog(); try log.append("\u{1b}[31mERROR\u{1b}[0m line\n")
        for scale in [1.0, 1.6] {
            for dark in [false, true] {
                for content in [DisplayContent.code(DisplayCode(text: "let x = \"🙂\"\n" + String(repeating: "long ", count: 100), language: "swift")), .diff(patch), .log(log)] {
                    let session = SourceSurfaceSession(content: content)
                    let host = NSHostingView(rootView: SourceSurfaceView(session: session)
                        .modifier(SoftmaxTheme()).environment(\.softmaxTextScale, scale)
                        .environment(\.colorScheme, dark ? .dark : .light))
                    let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 320, height: 240),
                                          styleMask: [.borderless], backing: .buffered, defer: false)
                    window.isReleasedWhenClosed = false
                    window.appearance = NSAppearance(named: dark ? .darkAqua : .aqua)
                    window.contentView = host; window.orderBack(nil)
                    defer { window.contentView = nil; window.close() }
                    host.frame = NSRect(x: 0, y: 0, width: 320, height: 240)
                    host.layoutSubtreeIfNeeded()
                    RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.1))
                    // Only the source views: a field editor or selectable label is not one.
                    let textViews = descendants(host).compactMap { $0 as? NSTextView }.filter {
                        ["Terminal output", "Read-only source with line numbers"].contains($0.accessibilityLabel() ?? "")
                    }
                    XCTAssertFalse(textViews.isEmpty)
                    for text in textViews {
                        XCTAssertFalse(text.isEditable); XCTAssertTrue(text.isSelectable)
                        XCTAssertFalse(text.isAutomaticLinkDetectionEnabled)
                        let font = try XCTUnwrap(text.textStorage?.attribute(.font, at: 0, effectiveRange: nil) as? NSFont)
                        XCTAssertEqual(font.pointSize, SoftmaxDesignTokens.fontBody * scale, accuracy: 0.01)
                        XCTAssertTrue(font.isFixedPitch)
                        let scroll = try XCTUnwrap(text.enclosingScrollView)
                        let frame = scroll.convert(scroll.bounds, to: host)
                        XCTAssertGreaterThan(frame.height, 20)
                        XCTAssertGreaterThan(frame.width, 40)
                        XCTAssertTrue(host.bounds.insetBy(dx: -1, dy: -1).contains(frame), "clipped viewport \(frame)")
                        XCTAssertTrue(scroll.hasHorizontalScroller)
                    }
                }
            }
        }
    }

    func testSyntaxAndANSITonesHaveWCAGContrastInBothAppearances() throws {
        for dark in [false, true] {
            let background = NSColor(dark ? SoftmaxDesignTokens.Dark.background : SoftmaxDesignTokens.Light.background)
            for tone in 0...3 {
                let foreground = SourceSurfaceStyle.color(tone, dark: dark, high: false)
                let a = try luminance(foreground), b = try luminance(background)
                XCTAssertGreaterThanOrEqual((max(a, b) + 0.05) / (min(a, b) + 0.05), 4.5)
            }
            let rendered = SourceSurfaceStyle.render("let x = \"hello\"", language: "swift", scale: 1, dark: dark)
            XCTAssertTrue(rendered.string.hasPrefix("1  let"))
            XCTAssertNotEqual(rendered.attribute(.foregroundColor, at: 3, effectiveRange: nil) as? NSColor,
                              rendered.attribute(.foregroundColor, at: 7, effectiveRange: nil) as? NSColor)
        }
    }

    func testReviewCallbackIsOnceOnlyAndReleasedOnClose() {
        let session = SourceSurfaceSession(content: .diff(DisplayDiff(text: "@@ -1 +1 @@\n-a\n+b", review: true)))
        var calls: [(Int, Bool)] = []
        session.onDecision = { calls.append(($0, $1)) }
        session.decide(0, approved: false); session.decide(0, approved: true); session.decide(1, approved: true)
        XCTAssertEqual(calls.count, 1); XCTAssertFalse(calls[0].1)
        session.release(); session.decide(0, approved: true)
        XCTAssertNil(session.onDecision); XCTAssertTrue(session.text.isEmpty)
        XCTAssertEqual(calls.count, 1)
    }

    private func descendants(_ view: NSView) -> [NSView] { [view] + view.subviews.flatMap(descendants) }
    private func luminance(_ color: NSColor) throws -> Double {
        let rgb = try XCTUnwrap(color.usingColorSpace(.sRGB))
        func linear(_ c: CGFloat) -> Double { c <= 0.04045 ? Double(c) / 12.92 : pow((Double(c) + 0.055) / 1.055, 2.4) }
        return 0.2126 * linear(rgb.redComponent) + 0.7152 * linear(rgb.greenComponent) + 0.0722 * linear(rgb.blueComponent)
    }
}
