import XCTest
@testable import SoftmaxCore

final class PlacePresenceTests: XCTestCase {
    private let browser = RunningCompanionApp(bundleID: "com.google.Chrome", name: "Chrome", pid: 1)
    private func place(_ id: String = "https://example.com", icon: Data? = nil) -> HubPlace {
        HubPlace(id: id, name: "Example", icon: icon, inFront: true)
    }
    private func context() -> CompanionAppContext {
        .init(foreground: browser, running: [browser], browserBundleID: browser.bundleID)
    }
    func testSiteWithAndWithoutIconAndSameRevisionReplacement() throws {
        var context = context()
        let bytes = Data(base64Encoded: "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aX1cAAAAASUVORK5CYII=")!
        context.routerReported(places: [place(icon: bytes)])
        var icon = try XCTUnwrap(CompanionApps.icons(context: context, pending: []).first)
        XCTAssertEqual(icon.label, "Example (example.com)")
        XCTAssertEqual(icon.place?.icon, bytes)
        XCTAssertEqual(icon.symbol, "E")
        context.routerReported(places: [place("https://other.example")])
        icon = try XCTUnwrap(CompanionApps.icons(context: context, pending: []).first)
        XCTAssertNil(icon.place?.icon)
        XCTAssertEqual(icon.label, "Example (other.example)")
        XCTAssertTrue(HubPlace.validPNG(bytes))
    }
    func testSwitchDisconnectAndOldRouterForgetPage() {
        var context = context()
        context.routerReported(places: [place()])
        context.routerTold(bundleID: "com.example.editor")
        XCTAssertTrue(context.places.isEmpty)
        context.routerReported(places: [place()])
        context.routerDisconnected()
        XCTAssertTrue(context.places.isEmpty)
        XCTAssertEqual(CompanionApps.icons(context: context, pending: []).first?.id, browser.bundleID)
        context.routerReported(places: [place()])
        context.routerReported(activeApp: "computer")
        XCTAssertTrue(context.places.isEmpty)
        XCTAssertNil(CompanionApps.icons(context: context, pending: []).first?.place)
    }
    func testV9BrowserFallbackNeedsNoExtensionAndAmbiguityClearsSite() {
        var context = CompanionAppContext(foreground: browser, running: [browser])
        context.routerReported(places: [place()])
        XCTAssertEqual(CompanionApps.icons(context: context, pending: []).first?.id, "https://example.com")
        context.routerReported(places: [])
        XCTAssertEqual(CompanionApps.icons(context: context, pending: []).first?.id, browser.bundleID)
        XCTAssertNil(CompanionApps.icons(context: context, pending: []).first?.place)
    }
    func testApplicationAndGameUseTheSameDisplayRecord() {
        for domain in ["editor", "minecraft", "mindustry"] {
            var context = context()
            context.routerReported(places: [place("app:\(domain)")])
            let icon = CompanionApps.icons(context: context, pending: []).first
            XCTAssertEqual(icon?.label, "Example")
            XCTAssertEqual(icon?.symbol, "E")
            XCTAssertEqual(icon?.place?.id, "app:\(domain)")
        }
    }
    func testStrictSnapshotAndIconBounds() {
        let fields: [String: Any] = ["id": "https://example.com", "device": String(repeating: "a", count: 64),
            "attribution": "inferred", "name": "Example", "icon": NSNull(), "coglets": [], "in_front": true]
        var snapshot: [String: Any] = ["type": "place_presence", "revision": 1, "places": [fields], "pending_updates": []]
        XCTAssertEqual(ProcessHubLink.decodePlaces(snapshot)?.count, 1)
        snapshot["places"] = [fields, fields]
        XCTAssertNil(ProcessHubLink.decodePlaces(snapshot))
        var bad = fields
        bad["icon"] = "https://example.com/icon.png"
        XCTAssertNil(HubPlace.decode(bad))
        bad = fields; bad["in_front"] = 1
        XCTAssertNil(HubPlace.decode(bad))
        bad = fields; bad["attribution"] = "verified"
        XCTAssertNil(HubPlace.decode(bad))
        XCTAssertFalse(HubPlace.validPNG(Data(repeating: 0, count: 8193)))
    }
}
