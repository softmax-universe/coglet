import AppKit
import SoftmaxCore
import XCTest
@testable import Softmax

@MainActor final class WhiteboardStrokeTests: XCTestCase {
    private func event(_ type: NSEvent.EventType, _ point: CGPoint, in view: NSView) throws -> NSEvent {
        try XCTUnwrap(NSEvent.mouseEvent(with: type, location: view.convert(point, to: nil),
            modifierFlags: [], timestamp: 0, windowNumber: view.window?.windowNumber ?? 0,
            context: nil, eventNumber: 0, clickCount: 1, pressure: 1))
    }

    func testLongStrokePreviewAndCommitFollowPointerThroughRelease() throws {
        _ = NSApplication.shared
        let session = WhiteboardSession(DisplayWhiteboard())
        let view = WhiteboardCanvas(frame: NSRect(x: 0, y: 0, width: 640, height: 480))
        let window = NSWindow(contentRect: view.bounds, styleMask: [.borderless],
                              backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = view
        defer { window.contentView = nil; window.close() }
        view.session = session
        let start = CGPoint(x: 40, y: 60)
        try view.mouseDown(with: event(.leftMouseDown, start, in: view))
        // Far past the limit. Dyadic coordinates survive the window/view conversion exactly.
        var samples = [view.canvasPoint(start)]
        for index in 1...4096 {
            let point = CGPoint(x: 40 + Double(index) / 8, y: 60 + Double(index % 64) / 2)
            samples.append(view.canvasPoint(point))
            try view.mouseDragged(with: event(.leftMouseDragged, point, in: view))
            XCTAssertLessThanOrEqual(view.points.count, 512)
            XCTAssertEqual(view.points.first, view.canvasPoint(start))
            XCTAssertEqual(view.points.last, view.canvasPoint(point))
            XCTAssertTrue(view.points.allSatisfy { $0.x.isFinite && $0.y.isFinite })
        }
        // A distinct endpoint outside the old prefix: assert native preview pixels,
        // not just the sampler array, at 1x in the actual canvas transform.
        let preview = CGPoint(x: 570, y: 250)
        try view.mouseDragged(with: event(.leftMouseDragged, preview, in: view))
        let bitmap = try XCTUnwrap(NSBitmapImageRep(bitmapDataPlanes: nil,
            pixelsWide: 640, pixelsHigh: 480, bitsPerSample: 8, samplesPerPixel: 4,
            hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0))
        bitmap.size = view.bounds.size
        view.cacheDisplay(in: view.bounds, to: bitmap)
        var hasInk = false
        for dx in -2...2 {
            for dy in -2...2 {
                let color = try XCTUnwrap(bitmap.colorAt(x: Int(preview.x) + dx, y: Int(preview.y) + dy)?
                    .usingColorSpace(.sRGB))
                hasInk = hasInk || max(color.redComponent, color.greenComponent, color.blueComponent) < 0.4
            }
        }
        XCTAssertTrue(hasInk, "The native preview must draw the tail at the current pointer")
        let paper = try XCTUnwrap(bitmap.colorAt(x: 600, y: 40)?.usingColorSpace(.sRGB))
        XCTAssertLessThan(0.9, paper.redComponent, "Ink must stand out from rendered paper, not an empty bitmap")
        let release = CGPoint(x: 600, y: 320)
        try view.mouseUp(with: event(.leftMouseUp, release, in: view))
        let stroke = try XCTUnwrap(session.board.elements.first)
        XCTAssertEqual(stroke.kind, .stroke)
        XCTAssertEqual(stroke.author, "user")
        XCTAssertEqual(stroke.points.first, view.canvasPoint(start))
        XCTAssertEqual(stroke.points.last, view.canvasPoint(release))
        XCTAssertEqual(stroke.points.count, 512)
        // The whole path survives, its beginning included, not only the endpoints.
        for sample in samples {
            let distance = zip(stroke.points, stroke.points.dropFirst()).map { a, b -> Double in
                let dx = b.x - a.x, dy = b.y - a.y, length = dx * dx + dy * dy
                let t = length > 0 ? min(1, max(0, ((sample.x - a.x) * dx + (sample.y - a.y) * dy) / length)) : 0
                return hypot(sample.x - a.x - t * dx, sample.y - a.y - t * dy)
            }.min() ?? .infinity
            XCTAssertLessThan(distance, 1)
        }
        XCTAssertTrue(stroke.points.allSatisfy { $0.x.isFinite && $0.y.isFinite })
        XCTAssertTrue(view.points.isEmpty)
        XCTAssertEqual(session.userRevision, 1)
        try session.board.validate()
        try session.apply([.undo], user: true)
        XCTAssertTrue(session.board.elements.isEmpty)
    }

    func testShortStrokeAndCircleIncludeReleaseWithoutDuplicateSamples() throws {
        for tool in [WhiteboardCanvas.Tool.draw, .circle] {
            let session = WhiteboardSession(DisplayWhiteboard())
            let view = WhiteboardCanvas(frame: NSRect(x: 0, y: 0, width: 640, height: 480))
            view.session = session; view.tool = tool
            let start = CGPoint(x: 40, y: 60), middle = CGPoint(x: 80, y: 90)
            let end = CGPoint(x: 120, y: 140)
            try view.mouseDown(with: event(.leftMouseDown, start, in: view))
            try view.mouseDragged(with: event(.leftMouseDragged, middle, in: view))
            try view.mouseDragged(with: event(.leftMouseDragged, middle, in: view))
            try view.mouseUp(with: event(.leftMouseUp, end, in: view))
            let element = try XCTUnwrap(session.board.elements.first)
            XCTAssertEqual(element.kind, tool == .circle ? .circle : .stroke)
            let expected = (tool == .circle ? [start, end] : [start, middle, end]).map { view.canvasPoint($0) }
            XCTAssertEqual(element.points, expected)
            try session.board.validate()
            XCTAssertTrue(view.points.isEmpty)
        }
    }

    func testLongStrokeRefusalIsAtomicAndReleasedSessionCannotCommit() throws {
        let full = DisplayWhiteboard(elements: (0..<256).map {
            .init(id: "label-\($0)", kind: .label, points: [.init(0, 0)], text: "Full")
        })
        try full.validate()
        for closed in [false, true] {
            let session = WhiteboardSession(full)
            let view = WhiteboardCanvas(frame: .zero)
            view.session = session
            var error = ""
            view.onError = { error = $0 }
            try view.mouseDown(with: event(.leftMouseDown, CGPoint(x: 30, y: 30), in: view))
            for index in 1...1024 {
                try view.mouseDragged(with: event(.leftMouseDragged, CGPoint(x: index % 500, y: 100), in: view))
            }
            if closed { session.release() }
            try view.mouseUp(with: event(.leftMouseUp, CGPoint(x: 600, y: 400), in: view))
            XCTAssertTrue(view.points.isEmpty)
            XCTAssertEqual(session.revision, 0)
            if closed {
                XCTAssertTrue(session.board.elements.isEmpty)
                XCTAssertTrue(session.released)
            } else {
                XCTAssertEqual(session.board, full)
                XCTAssertFalse(error.isEmpty)
                try session.apply([.undo])
                XCTAssertEqual(session.board, full, "Refusal must not append undo history")
            }
        }
    }
}
