import AppKit
import XCTest
@testable import Softmax

/// The Console window takes the theme chosen in Settings.
@MainActor
final class ConsoleAppearanceTests: XCTestCase {
    func testThemeSettingMapsToWindowAppearance() {
        XCTAssertEqual(ConsoleWindowController.windowAppearanceName(for: "Light"), .aqua)
        XCTAssertEqual(ConsoleWindowController.windowAppearanceName(for: "Dark"), .darkAqua)
        XCTAssertNil(ConsoleWindowController.windowAppearanceName(for: "System"))
        XCTAssertNil(ConsoleWindowController.windowAppearanceName(for: nil), "never chosen")
    }
}
