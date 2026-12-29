import AppKit
import XCTest
@testable import SoftmaxCore
@testable import Softmax
import SoftmaxAppSurface

/// The displays are simulated; the panel, its frame and its drop handler are the real ones.
@MainActor
final class OrbPlacementTests: XCTestCase {
    private let primary = OrbScreen(display: "primary", frame: CGRect(x: 0, y: 0, width: 1440, height: 900),
                                    visibleFrame: CGRect(x: 0, y: 0, width: 1440, height: 875))
    private let second = OrbScreen(display: "second", frame: CGRect(x: 1440, y: 0, width: 1920, height: 1080),
                                   visibleFrame: CGRect(x: 1440, y: 0, width: 1920, height: 1055))
    /// Today's spot on the primary display, after snapping to its right edge.
    private let unsaved = CGPoint(x: 1356, y: 100)

    private func makePreferences() throws -> OrbPreferences {
        let suite = "OrbPlacementTests-\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        addTeardownBlock { UserDefaults.standard.removePersistentDomain(forName: suite) }
        return OrbPreferences(defaults: defaults)
    }

    /// Shows a new orb as a fresh launch would, optionally drags it, and returns where it ends up.
    private func launch(_ screens: [OrbScreen], preferences: OrbPreferences?,
                        dragTo target: CGPoint? = nil) throws -> CGPoint {
        _ = NSApplication.shared
        let overlay = OrbOverlay(model: ShellModel(testing: true), preferences: preferences) {
            .init(all: screens, main: screens.first)
        }
        let others = NSApp.windows
        overlay.setVisible(true)
        defer { overlay.setVisible(false) }
        let panel = try XCTUnwrap(NSApp.windows.first { window in
            window.identifier?.rawValue == "softmax.orb" && !others.contains { $0 === window }
        })
        if let target {
            panel.setFrameOrigin(target)
            try XCTUnwrap(panel.contentView as? OrbButton).onDrop?()
        }
        return try XCTUnwrap(overlay.orbFrame).origin
    }

    func testNothingSavedUsesTheUsualSpot() throws {
        let preferences = try makePreferences()
        XCTAssertEqual(try launch([primary, second], preferences: preferences), unsaved)
        XCTAssertNil(preferences.placement, "only a drag is saved")
    }

    func testDragIsRestoredOnTheSameScreen() throws {
        let preferences = try makePreferences()
        let dropped = try launch([primary], preferences: preferences, dragTo: CGPoint(x: 90, y: 500))
        XCTAssertEqual(dropped, CGPoint(x: 16, y: 500))
        XCTAssertEqual(try launch([primary], preferences: preferences), dropped)
    }

    func testDragIsRestoredOnASecondScreenAndKeptWhileThatScreenIsGone() throws {
        let preferences = try makePreferences()
        let dropped = try launch([primary, second], preferences: preferences, dragTo: CGPoint(x: 3200, y: 700))
        XCTAssertEqual(dropped, CGPoint(x: 3276, y: 700))
        XCTAssertEqual(try launch([primary, second], preferences: preferences), dropped)
        XCTAssertEqual(try launch([primary], preferences: preferences), unsaved)
        XCTAssertEqual(try launch([primary, second], preferences: preferences), dropped)
    }

    func testTestingShellKeepsNoSpot() throws {
        let key = "floatingOrbPlacement"
        let before = UserDefaults.standard.dictionary(forKey: key) as NSDictionary?
        _ = try launch([primary], preferences: nil, dragTo: CGPoint(x: 16, y: 500))
        XCTAssertEqual(UserDefaults.standard.dictionary(forKey: key) as NSDictionary?, before)
        XCTAssertEqual(try launch([primary], preferences: nil), unsaved)
    }
}
