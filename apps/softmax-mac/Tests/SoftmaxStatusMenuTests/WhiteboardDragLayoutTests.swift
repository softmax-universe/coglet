import AppKit
import SoftmaxCore
import SwiftUI
import XCTest
@testable import Softmax

@MainActor final class WhiteboardDragLayoutTests: XCTestCase {
    func testDragTargetsAtMinimumWindowAllTextSizesAndAppearances() throws {
        for dark in [false, true] {
            for scale in [1.0, 1.3, 1.6] {
                var frames: [String: CGRect] = [:]
                let host = NSHostingView(rootView: WhiteboardSurfaceView(
                    session: WhiteboardSession(DisplayWhiteboard()), dragFrames: { frames = $0 })
                    .environment(\.softmaxTextScale, scale).environment(\.colorScheme, dark ? .dark : .light))
                host.sizingOptions = []
                let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 320, height: 360),
                    styleMask: [.titled, .closable, .resizable], backing: .buffered, defer: false)
                window.isReleasedWhenClosed = false
                window.appearance = NSAppearance(named: dark ? .darkAqua : .aqua)
                window.contentView = host
                window.setContentSize(NSSize(width: 320, height: 360))
                window.orderBack(nil)
                defer { window.contentView = nil; window.close() }
                RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.2))
                host.layoutSubtreeIfNeeded()
                XCTAssertEqual(host.bounds.size, NSSize(width: 320, height: 360))
                let svg = try XCTUnwrap(frames["Drag SVG"]), png = try XCTUnwrap(frames["Drag PNG"])
                for rect in [svg, png] {
                    XCTAssertGreaterThan(rect.height, 24)
                    XCTAssertGreaterThan(rect.width, 60)
                    XCTAssertGreaterThanOrEqual(rect.minX, 0)
                    XCTAssertLessThanOrEqual(rect.maxX, 308 + 1, "targets must not require horizontal scrolling")
                    XCTAssertGreaterThanOrEqual(rect.minY, -1)
                    XCTAssertTrue(host.bounds.insetBy(dx: -1, dy: -1).contains(rect))
                }
                XCTAssertLessThanOrEqual(svg.maxX + 11, png.minX)
                XCTAssertEqual(svg.height, png.height, accuracy: 1)
                try assertContrast(dark: dark, scale: scale)
            }
        }
    }

    private func assertContrast(dark: Bool, scale: Double) throws {
        let controls = WhiteboardDragControls(provider: { _ in NSItemProvider() })
            .environment(\.softmaxTextScale, scale).environment(\.colorScheme, dark ? .dark : .light)
            .frame(width: 296, height: 50)
        let renderer = ImageRenderer(content: controls)
        renderer.scale = 1
        let bitmap = try XCTUnwrap(renderer.nsImage?.tiffRepresentation.flatMap(NSBitmapImageRep.init(data:)))
        func luminance(_ x: Int, _ y: Int) throws -> Double {
            let color = try XCTUnwrap(bitmap.colorAt(x: x, y: y)?.usingColorSpace(.sRGB))
            func linear(_ c: CGFloat) -> Double { c <= 0.04045 ? Double(c) / 12.92 : pow((Double(c) + 0.055) / 1.055, 2.4) }
            return 0.2126 * linear(color.redComponent) + 0.7152 * linear(color.greenComponent) + 0.0722 * linear(color.blueComponent)
        }
        let paper = try luminance(8, 25)
        var contrast = 1.0
        for y in 15..<35 {
            for x in 12..<65 {
                let ink = try luminance(x, y)
                contrast = max(contrast, (max(ink, paper) + 0.05) / (min(ink, paper) + 0.05))
            }
        }
        XCTAssertGreaterThanOrEqual(contrast, 4.5, "actual drag target text at 1x")
    }
}
