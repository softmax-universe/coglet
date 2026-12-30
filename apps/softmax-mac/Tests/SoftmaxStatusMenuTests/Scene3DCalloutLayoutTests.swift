import AppKit
import SoftmaxCore
import SwiftUI
import XCTest
@testable import Softmax

/// Native SwiftUI measurements of the same label and Layout used by Scene3DPins.
@MainActor final class Scene3DCalloutLayoutTests: XCTestCase {
    private final class ProbeView: NSView {}
    private struct BoundsProbe: NSViewRepresentable {
        func makeNSView(context: Context) -> ProbeView { ProbeView() }
        func updateNSView(_ nsView: ProbeView, context: Context) {}
    }

    func testTwoLineBackgroundAndInkStayInsideEveryEdgeAtEveryTextSize() throws {
        for scheme in [ColorScheme.light, .dark] {
            for scale in [1.0, 1.3, 1.6] {
                // 80 pt is Scene3DSurfaceView's minimum scene height; 320 pt is the window minimum width.
                for size in [CGSize(width: 320, height: 80), CGSize(width: 640, height: 360)] {
                    for point in [CGPoint(x: 0, y: 0), CGPoint(x: size.width, y: 0),
                                  CGPoint(x: 0, y: size.height), CGPoint(x: size.width, y: size.height),
                                  CGPoint(x: size.width / 2, y: 0), CGPoint(x: size.width / 2, y: size.height),
                                  CGPoint(x: 0, y: size.height / 2), CGPoint(x: size.width, y: size.height / 2)] {
                        for text in ["Upper label\nLower label", String(repeating: "Long wrapping callout label ", count: 8)] {
                            try check(text: text, size: size, point: point, scale: scale, scheme: scheme)
                        }
                    }
                }
            }
        }
    }

    private func check(size: CGSize, point: CGPoint, scale: Double, scheme: ColorScheme) throws {
        let content = Scene3DCalloutLayout(point: point) {
            Scene3DCalloutLabel(text: "Upper label\nLower label")
                .background(BoundsProbe())
        }
        .frame(width: size.width, height: size.height)
        .environment(\.softmaxTextScale, scale)
        .environment(\.colorScheme, scheme)
        let host = NSHostingView(rootView: content)
        host.sizingOptions = []
        let window = NSWindow(contentRect: CGRect(origin: .zero, size: size), styleMask: [.borderless],
                              backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.appearance = NSAppearance(named: scheme == .dark ? .darkAqua : .aqua)
        window.contentView = host
        defer { window.contentView = nil; window.close() }
        host.frame = CGRect(origin: .zero, size: size)
        window.orderBack(nil)
        host.layoutSubtreeIfNeeded()
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.02))
        host.layoutSubtreeIfNeeded()
        // The representable is behind the padded label, so this is the actual background bounds.
        func probe(_ view: NSView) -> NSView? {
            if view is ProbeView { return view }
            return view.subviews.lazy.compactMap { probe($0) }.first
        }
        let measured = try XCTUnwrap(probe(host))
        let rect = measured.convert(measured.bounds, to: host)
        let context = "\(scheme), scale \(scale), viewport \(size), pin \(point), label \(rect)"
        XCTAssertTrue(host.bounds.contains(rect), context)
        XCTAssertGreaterThan(rect.height, SoftmaxDesignTokens.fontCaption * scale * 2 + 8, context)
        XCTAssertLessThanOrEqual(rect.width, 200, context)

        // Render only the measured label at exactly 1 pixel per point. No screenshot references are changed.
        let bitmap = try XCTUnwrap(NSBitmapImageRep(bitmapDataPlanes: nil,
            pixelsWide: Int(ceil(rect.width)), pixelsHigh: Int(ceil(rect.height)), bitsPerSample: 8,
            samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB,
            bytesPerRow: 0, bitsPerPixel: 0))
        bitmap.size = rect.size
        host.cacheDisplay(in: rect, to: bitmap)
        let background = try luminance(bitmap, x: 2, y: bitmap.pixelsHigh / 2)
        var upper = 1.0, lower = 1.0
        var inkBounds = CGRect.null
        for y in 0..<bitmap.pixelsHigh {
            for x in 0..<bitmap.pixelsWide {
                let ink = try luminance(bitmap, x: x, y: y)
                let ratio = (max(ink, background) + 0.05) / (min(ink, background) + 0.05)
                if y < bitmap.pixelsHigh / 2 { upper = max(upper, ratio) }
                else { lower = max(lower, ratio) }
                // Ignore rounded background corners; only text occupies this interior.
                if ratio >= 4.5, x >= 6, x < bitmap.pixelsWide - 6 {
                    inkBounds = inkBounds.union(CGRect(x: x, y: y, width: 1, height: 1))
                }
            }
        }
        XCTAssertGreaterThanOrEqual(upper, 4.5, context)
        XCTAssertGreaterThanOrEqual(lower, 4.5, context)
        XCTAssertFalse(inkBounds.isNull, context)
        XCTAssertGreaterThanOrEqual(inkBounds.minX, 7, context)
        XCTAssertLessThanOrEqual(inkBounds.maxX, CGFloat(bitmap.pixelsWide) - 7, context)
        XCTAssertGreaterThanOrEqual(inkBounds.minY, 3, context)
        XCTAssertLessThanOrEqual(inkBounds.maxY, CGFloat(bitmap.pixelsHigh) - 3, context)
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
