import AppKit
import SoftmaxCore
import SwiftUI
import XCTest
@testable import Softmax

@MainActor final class WhiteboardLayoutTests: XCTestCase {
    func testWideUnicodeUsesMeasuredLinesInCanvasAndSVG() throws {
        for text in [String(repeating: "漢", count: 24), String(repeating: "👩🏽‍💻", count: 24),
                     "ASCII 漢字 e\u{301} 👩🏽‍💻\n" + String(repeating: "界", count: 24)] {
            let layout = WhiteboardExport.textLayout(text)
            XCTAssertGreaterThan(layout.count, 1)
            XCTAssertEqual(layout.map(\.text).joined(), text.replacingOccurrences(of: "\n", with: ""))
            let element = DisplayWhiteboard.Element(kind: .label, points: [.init(0, 0)], text: text)
            let rect = WhiteboardExport.textBounds(element)
            XCTAssertEqual(rect.height, layout.reduce(24) { $0 + $1.height })
            let font = NSFont(name: "Menlo", size: 16)!
            for line in layout {
                let rendered = (line.text as NSString).size(withAttributes: [.font: font])
                XCTAssertLessThanOrEqual(rendered.width, 256)
                XCTAssertLessThanOrEqual(rendered.width, line.width + 1)
                XCTAssertLessThanOrEqual(rendered.height, line.height)
            }
            let board = DisplayWhiteboard(elements: [element])
            let svg = String(decoding: WhiteboardExport.svg(board), as: UTF8.self)
            XCTAssertEqual(svg.components(separatedBy: "<tspan ").count - 1, layout.count)
            for line in layout where !line.text.isEmpty {
                XCTAssertTrue(svg.contains(">\(line.text)</tspan>"))
            }
            XCTAssertTrue(svg.contains("xml:space=\"preserve\""))
            XCTAssertTrue(svg.contains("lengthAdjust=\"spacingAndGlyphs\""))
            XCTAssertNotNil(WhiteboardPainter.png(board))
        }
    }
    func testCanvasTransformAndBoundedZoom() {
        let view = WhiteboardCanvas(frame: NSRect(x: 0, y: 0, width: 640, height: 480))
        let centre = CGPoint(x: 320, y: 240)
        let original = view.canvasPoint(centre)
        view.setZoom(2)
        XCTAssertEqual(view.canvasPoint(centre).x, original.x, accuracy: 0.001)
        XCTAssertEqual(view.canvasPoint(centre).y, original.y, accuracy: 0.001)
        view.setZoom(100); XCTAssertEqual(view.zoom, 8)
        view.setZoom(-1); XCTAssertEqual(view.zoom, 0.1)
    }
    func testMinimumWindowLargeTextAndBothAppearancesKeepCanvasInsideWindow() throws {
        for scheme in [ColorScheme.light, .dark] {
            let session = WhiteboardSession(DisplayWhiteboard())
            let host = NSHostingView(rootView: WhiteboardSurfaceView(session: session)
                .modifier(SoftmaxTheme()).environment(\.softmaxTextScale, 1.6).environment(\.colorScheme, scheme))
            let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 320, height: 360),
                                  styleMask: [.titled, .closable, .resizable], backing: .buffered, defer: false)
            window.isReleasedWhenClosed = false
            window.contentView = host
            window.orderBack(nil)
            defer { window.contentView = nil; window.close() }
            host.layoutSubtreeIfNeeded()
            RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.2))
            func canvas(_ view: NSView) -> WhiteboardCanvas? {
                (view as? WhiteboardCanvas) ?? view.subviews.lazy.compactMap { canvas($0) }.first
            }
            let view = try XCTUnwrap(canvas(host))
            let frame = view.convert(view.bounds, to: host)
            XCTAssertGreaterThan(frame.height, 40)
            XCTAssertGreaterThan(frame.width, 200)
            XCTAssertTrue(host.bounds.insetBy(dx: -1, dy: -1).contains(frame))
        }
    }
    func testExportAndFixedCanvasContrastInBothThemesAtOneX() throws {
        let board = DisplayWhiteboard(elements: [.init(id: "text", kind: .sticky, points: [.init(0, 0)], text: "WWWW")])
        let png = try XCTUnwrap(WhiteboardPainter.png(board))
        let image = try XCTUnwrap(NSBitmapImageRep(data: png))
        XCTAssertGreaterThan(image.pixelsWide, 200)
        XCTAssertLessThanOrEqual(image.pixelsWide, 4096)
        func luminance(_ color: NSColor) throws -> Double {
            let color = try XCTUnwrap(color.usingColorSpace(.sRGB))
            func linear(_ v: CGFloat) -> Double { v <= 0.04045 ? Double(v) / 12.92 : pow((Double(v) + 0.055) / 1.055, 2.4) }
            return 0.2126 * linear(color.redComponent) + 0.7152 * linear(color.greenComponent) + 0.0722 * linear(color.blueComponent)
        }
        // Canvas uses its own paper and ink, deliberately independent of the surrounding appearance.
        for background in [NSColor.white, WhiteboardPainter.paper] {
            let ratio = (try luminance(background) + 0.05) / (try luminance(WhiteboardPainter.ink) + 0.05)
            XCTAssertGreaterThanOrEqual(ratio, 4.5)
        }
        var darkest = 1.0
        for x in 35..<140 {
            for y in 30..<70 {
                darkest = min(darkest, try luminance(XCTUnwrap(image.colorAt(x: x, y: y))))
            }
        }
        XCTAssertLessThan(darkest, 0.15, "PNG must contain the rendered label, not an empty bitmap")
    }
    func testWindowSessionIsSharedAndBothClosePathsReleaseIt() throws {
        _ = NSApplication.shared
        for userClose in [false, true] {
            let host = AppKitDisplaySurfaceHost()
            let manager = DisplaySurfaceManager(host: host)
            // The earlier iteration's closed window may still be listed, under the same title.
            let earlier = NSApp.windows
            let id = try manager.open(.whiteboard(DisplayWhiteboard()))
            let session = try XCTUnwrap(manager.whiteboard(id))
            try session.apply([.put(.init(id: "note", kind: .label, points: [.init(0, 0)], text: "Visible"))])
            if userClose {
                let window = try XCTUnwrap(NSApp.windows.first {
                    $0.title == "Whiteboard" && !earlier.contains($0)
                })
                window.performClose(nil)
            } else { manager.close(id) }
            XCTAssertTrue(session.released)
            XCTAssertTrue(session.board.elements.isEmpty)
            XCTAssertTrue(manager.list().isEmpty)
            XCTAssertThrowsError(try session.apply([.clear]))
        }
    }
}
