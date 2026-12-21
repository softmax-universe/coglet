import AppKit
import SwiftUI
import XCTest
@testable import Softmax

@MainActor
private final class CanvasRenderState: ObservableObject {
    @Published var blue = false
}

private struct CanvasRenderProbe: View {
    @ObservedObject var state: CanvasRenderState
    var body: some View { state.blue ? Color.blue : Color.red }
}

@MainActor
final class BabybearWindowSizingTests: XCTestCase {
    func testCanvasStillRendersDeferredUpdatesWithoutResizingWindow() throws {
        _ = NSApplication.shared
        let panel = NSPanel(contentRect: NSRect(x: 0, y: 0, width: 120, height: 120),
                            styleMask: [.borderless], backing: .buffered, defer: false)
        let button = NSButton(frame: NSRect(x: 0, y: 0, width: 120, height: 120))
        panel.contentView = button
        let state = CanvasRenderState()
        let artwork = BabybearCanvas(rootView: CanvasRenderProbe(state: state))
        artwork.sizingOptions = []
        artwork.frame = button.bounds
        button.addSubview(artwork)
        panel.orderFront(nil)
        defer { panel.orderOut(nil) }
        let frame = panel.frame
        func pixel() throws -> NSColor {
            RunLoop.current.run(until: Date().addingTimeInterval(0.1))
            artwork.layoutSubtreeIfNeeded()
            let bitmap = try XCTUnwrap(artwork.bitmapImageRepForCachingDisplay(in: artwork.bounds))
            artwork.cacheDisplay(in: artwork.bounds, to: bitmap)
            return try XCTUnwrap(bitmap.colorAt(x: bitmap.pixelsWide / 2,
                                                y: bitmap.pixelsHigh / 2)?.usingColorSpace(.deviceRGB))
        }
        for blue in [false, true, false] {
            state.blue = blue
            let color = try pixel()
            if blue {
                XCTAssertGreaterThan(color.blueComponent, color.redComponent + 0.5)
            } else {
                XCTAssertGreaterThan(color.redComponent, color.blueComponent + 0.5)
            }
            XCTAssertEqual(panel.frame, frame)
            XCTAssertEqual(artwork.frame, button.bounds)
            XCTAssertNil(artwork.hitTest(NSPoint(x: 60, y: 60)))
        }
    }

    func testNativeButtonsOwnArtworkSizing() throws {
        _ = NSApplication.shared
        let model = ShellModel(testing: true)
        let overlay = OrbOverlay(model: model)
        let face = FacePanelController(shell: model)
        overlay.setVisible(true)
        face.show()
        defer {
            overlay.setVisible(false)
            face.hide()
        }
        for identifier in ["softmax.orb", "softmax.face"] {
            let panel = try XCTUnwrap(NSApp.windows.first { $0.identifier?.rawValue == identifier })
            let button = try XCTUnwrap(panel.contentView as? NSButton)
            let artwork = try XCTUnwrap(button.subviews.first as? BabybearCanvas<BabybearPresence>)
            XCTAssertTrue(artwork.sizingOptions.isEmpty, identifier)
            artwork.needsUpdateConstraints = true
            XCTAssertFalse(artwork.needsUpdateConstraints, identifier)
            artwork.needsUpdateConstraints = false
            XCTAssertFalse(artwork.needsUpdateConstraints, identifier)
            let frame = panel.frame
            // A rendering update must not feed intrinsic artwork size back into
            // its fixed native window (the macOS 26 windowDidLayout crash).
            model.faceHost.revision += 1
            panel.layoutIfNeeded()
            XCTAssertEqual(panel.frame, frame, identifier)
            XCTAssertEqual(artwork.frame, button.bounds, identifier)
            XCTAssertNil(artwork.hitTest(.zero))
        }
    }
}
