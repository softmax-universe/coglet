import AppKit
import XCTest
@testable import Softmax

/// Display changes are simulated: the controller reads its visible frames from the test,
/// while the panel, its frame and the screen-change notification are the real ones.
@MainActor
final class FaceScreenRecoveryTests: XCTestCase {
    private let primary = CGRect(x: 0, y: 0, width: 1440, height: 875)
    private let right = CGRect(x: 1440, y: 0, width: 1920, height: 1055)
    private let left = CGRect(x: -1920, y: -200, width: 1920, height: 1055)

    @MainActor
    private final class Fixture {
        var screens: FacePanelController.Screens
        let model = ShellModel(testing: true)
        private(set) var face: FacePanelController!
        var panel: NSPanel { face.panel }
        /// The face's frame at each geometry callback.
        var notified: [CGRect] = []

        init(_ visible: [CGRect], at origin: CGPoint, shown: Bool = true) {
            _ = NSApplication.shared
            screens = .init(visible: visible, main: visible.first)
            // Weak: a controller that outlives its test must not trap on a later notification.
            face = FacePanelController(shell: model) { [weak self] in self?.screens ?? .init(visible: [], main: nil) }
            if shown { face.show() }
            panel.setFrameOrigin(origin)
            XCTAssertEqual(face.frame, CGRect(origin: origin, size: CGSize(width: 120, height: 120)))
            face.onChange = { [unowned self] in self.notified.append(self.face.frame) }
        }

        func change(to visible: [CGRect]) {
            screens = .init(visible: visible, main: visible.first)
            NotificationCenter.default.post(name: NSApplication.didChangeScreenParametersNotification,
                                            object: NSApp)
        }

        func close() {
            face.onChange = nil
            face.hide()
        }
    }

    private func assertMoved(_ fixture: Fixture, to origin: CGPoint,
                             file: StaticString = #filePath, line: UInt = #line) {
        let expected = CGRect(origin: origin, size: CGSize(width: 120, height: 120))
        XCTAssertEqual(fixture.face.frame, expected, file: file, line: line)
        XCTAssertEqual(fixture.panel.frame, expected, file: file, line: line)
        XCTAssertFalse(fixture.notified.isEmpty, "attached UI was not told", file: file, line: line)
        XCTAssertEqual(fixture.notified.last, expected, file: file, line: line)
    }

    func testRemovingTheFacesDisplayBringsItOntoARemainingOne() {
        let fixture = Fixture([primary, right], at: CGPoint(x: 3000, y: 900))
        defer { fixture.close() }
        fixture.change(to: [primary])
        assertMoved(fixture, to: CGPoint(x: 1320, y: 755))
        XCTAssertTrue(fixture.panel.isVisible)
        XCTAssertTrue(fixture.model.faceHost.visible)
        XCTAssertTrue(fixture.panel.styleMask.contains(.nonactivatingPanel))
        XCTAssertFalse(fixture.panel.isKeyWindow)
    }

    func testSmallerVisibleFrameKeepsTheWholeFaceInside() {
        let smaller = CGRect(x: 0, y: 70, width: 1024, height: 570)
        // Partly outside, then wholly outside.
        for (start, end) in [(CGPoint(x: 950, y: 20), CGPoint(x: 904, y: 70)),
                             (CGPoint(x: 1300, y: 700), CGPoint(x: 904, y: 520))] {
            let fixture = Fixture([primary], at: start)
            defer { fixture.close() }
            fixture.change(to: [smaller])
            assertMoved(fixture, to: end)
        }
    }

    func testSecondaryDisplayWithNegativeCoordinates() {
        let fixture = Fixture([primary, left], at: CGPoint(x: -1900, y: -180))
        defer { fixture.close() }
        fixture.change(to: [primary, left])
        XCTAssertEqual(fixture.face.frame.origin, CGPoint(x: -1900, y: -180))
        XCTAssertTrue(fixture.notified.isEmpty)
        // The secondary shrinks, then leaves, then returns as the only display.
        fixture.change(to: [primary, CGRect(x: -1850, y: -150, width: 1280, height: 700)])
        assertMoved(fixture, to: CGPoint(x: -1850, y: -150))
        fixture.change(to: [primary])
        assertMoved(fixture, to: CGPoint(x: 0, y: 0))
        fixture.change(to: [left])
        assertMoved(fixture, to: CGPoint(x: -120, y: 0))
    }

    func testPositionThatStillFitsIsKept() {
        let fixture = Fixture([primary, right], at: CGPoint(x: 1600, y: 300))
        defer { fixture.close() }
        // Another display leaving, and the face's own display shrinking around it.
        fixture.change(to: [right])
        fixture.change(to: [primary, CGRect(x: 1440, y: 100, width: 800, height: 600)])
        XCTAssertEqual(fixture.panel.frame.origin, CGPoint(x: 1600, y: 300))
        XCTAssertTrue(fixture.notified.isEmpty)
    }

    func testHiddenFaceIsRecoveredAndStaysHidden() {
        let fixture = Fixture([primary, right], at: CGPoint(x: 2000, y: 300), shown: false)
        defer { fixture.close() }
        fixture.change(to: [primary])
        assertMoved(fixture, to: CGPoint(x: 1320, y: 300))
        XCTAssertFalse(fixture.panel.isVisible)
        XCTAssertFalse(fixture.model.faceHost.visible)
    }
}
