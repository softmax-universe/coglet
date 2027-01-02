import CoreGraphics
import XCTest
#if canImport(SoftmaxScreen)
@testable import SoftmaxScreen
#endif

final class ScreenMonitorPrivacyTests: XCTestCase {
    private func window(_ title: String, height: Int = 600) -> [String: Any] {
        [kCGWindowOwnerPID as String: 7, kCGWindowName as String: title,
         kCGWindowBounds as String: ["X": 0, "Y": 0, "Width": 800, "Height": height]]
    }

    func testAPrivateWindowBehindAnotherIsSeen() {
        func shows(_ windows: [[String: Any]]?, _ bundle: String) -> Bool {
            ScreenMonitorService.showsPrivateWindow(windows) { _ in bundle }
        }
        XCTAssertTrue(shows([window("notes"), window("News (Incognito)")], "com.google.Chrome"))
        XCTAssertFalse(shows([window("News")], "com.google.Chrome"))
        XCTAssertTrue(shows([window("")], "com.apple.Passwords"))
        XCTAssertFalse(shows([window("", height: 24)], "com.apple.Passwords"), "its menu bar icon")
        XCTAssertTrue(shows(nil, ""), "an unreadable list")
    }
}
