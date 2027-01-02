import XCTest
@testable import Softmax

@MainActor final class MacMenuPrivacyTests: XCTestCase {
    func testOnePrivateWindowAnywhereClosesTheMenus() {
        let long = String(repeating: "a", count: 300) + " — Private Browsing"
        XCTAssertTrue(MacMenus.holdsPrivateWindow(["News", long], bundleID: "com.apple.Safari"))
        XCTAssertTrue(MacMenus.holdsPrivateWindow(["x - Google Chrome (Incognito)"], bundleID: "com.google.Chrome"))
        XCTAssertFalse(MacMenus.holdsPrivateWindow(["News"], bundleID: "com.apple.Safari"))
        XCTAssertFalse(MacMenus.holdsPrivateWindow(["incognito.md"], bundleID: "com.apple.TextEdit"))
    }
}
