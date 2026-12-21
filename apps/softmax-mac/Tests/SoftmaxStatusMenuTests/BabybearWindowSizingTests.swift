import AppKit
import SwiftUI
import XCTest
@testable import Softmax

@MainActor
final class BabybearWindowSizingTests: XCTestCase {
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
