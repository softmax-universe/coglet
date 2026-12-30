import XCTest
@testable import SoftmaxCore

final class BrowserIconReadinessTests: XCTestCase {
    func testChromeRequiresConfirmedEnabledExtensionEvenWithSnapshot() {
        let chrome = RunningCompanionApp(bundleID: "com.google.Chrome", name: "Chrome", pid: 1)
        var context = CompanionAppContext(foreground: chrome, running: [chrome])
        context.routerReported(places: [.init(id: "app:computer", name: "Computer", icon: nil, inFront: true)])
        for usable in [false, true, false, true, false] {
            context.browserBundleID = usable ? chrome.bundleID : nil
            XCTAssertEqual(CompanionApps.icons(context: context, pending: []).map(\.id),
                           [usable ? chrome.bundleID : "computer"])
        }
        context.routerReported(places: [])
        XCTAssertTrue(CompanionApps.icons(context: context, pending: []).isEmpty)
        context.routerReported(places: [.init(id: "https://example.com", name: "Example", icon: nil, inFront: true)])
        XCTAssertEqual(CompanionApps.icons(context: context, pending: []).first?.id, "https://example.com")
    }
    func testUnconnectedAppWithoutComputerUseHasNoIconButRetainsUnread() {
        let app = RunningCompanionApp(bundleID: "example.editor", name: "Editor", pid: 2)
        var context = CompanionAppContext(foreground: app, running: [app])
        context.routerReported(places: [])
        XCTAssertTrue(CompanionApps.icons(context: context, pending: []).isEmpty)
        let update = HubPendingDomainUpdate(domain: "computer", badge: .init(symbol: "C", label: "Computer"), count: 3)
        let icons = CompanionApps.icons(context: context, pending: [update])
        XCTAssertEqual(icons.first?.pending, update)
        XCTAssertNil(icons.first?.app)
    }
}
