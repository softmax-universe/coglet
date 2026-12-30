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
    func testV9SiteNeedsNoExtensionAndAmbiguityClearsSite() {
        var context = CompanionAppContext(foreground: browser, running: [browser])
        context.routerReported(places: [place()])
        XCTAssertEqual(CompanionApps.icons(context: context, pending: []).first?.id, "https://example.com")
        context.routerReported(places: [])
        XCTAssertNil(CompanionApps.icons(context: context, pending: []).first?.id)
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
    private func front(_ context: CompanionAppContext) throws -> CompanionAppIcon {
        try XCTUnwrap(CompanionApps.icons(context: context, pending: []).first)
    }
    private let editor = RunningCompanionApp(bundleID: "com.example.editor", name: "Editor", pid: 2)
    /// What the app applies for one v9 snapshot.
    private func report(_ places: [HubPlace], to context: inout CompanionAppContext,
                        pending: [HubPendingDomainUpdate] = []) {
        context.routerReported(activeApp: "computer", pending: pending)
        context.routerReported(places: places)
    }
    private func computer(inFront: Bool) -> HubPlace {
        HubPlace(id: "app:computer", name: "Computer", icon: nil, inFront: inFront)
    }
    func testConnectedSiteAndAppAreMarkedAndAnUnconnectedAppUsesComputer() throws {
        var web = context()
        report([computer(inFront: false), place()], to: &web)
        XCTAssertTrue(try front(web).isConnected)

        var app = CompanionAppContext(foreground: editor, running: [editor])
        report([computer(inFront: false), place("app:editor")], to: &app)
        XCTAssertTrue(try front(app).isConnected)

        // Its name claims nothing: only the router's record marks a place.
        let claims = RunningCompanionApp(bundleID: "com.example.softmax", name: "Softmax connected", pid: 3)
        var plain = CompanionAppContext(foreground: claims, running: [claims])
        report([computer(inFront: true)], to: &plain)
        let icon = try front(plain)
        XCTAssertFalse(icon.isConnected)
        XCTAssertEqual(icon.id, "computer")
        XCTAssertEqual(icon.label, "Computer use: \(claims.name)")
        XCTAssertNil(icon.place)
        XCTAssertNil(plain.domainByBundleID[claims.bundleID])
        XCTAssertEqual(CompanionApps.icons(context: plain, pending: []).count, 1)

        var browsing = context()
        report([computer(inFront: true)], to: &browsing)
        XCTAssertEqual(try front(browsing).id, browser.bundleID)
        XCTAssertFalse(try front(browsing).isConnected)
    }
    func testMarkGoesOnDisconnectAndSwitching() throws {
        var context = CompanionAppContext(foreground: editor, running: [editor, browser])
        report([place("app:editor")], to: &context)
        XCTAssertTrue(try front(context).isConnected)
        // The registration ends while its app stays in front.
        report([computer(inFront: true)], to: &context)
        XCTAssertFalse(try front(context).isConnected)
        XCTAssertEqual(try front(context).id, "computer")

        report([place("app:editor")], to: &context)
        context.updateApps(from: .init(foreground: browser, running: [editor, browser]))
        XCTAssertTrue(CompanionApps.icons(context: context, pending: []).allSatisfy { !$0.isConnected })

        report([place()], to: &context)
        context.routerTold(bundleID: editor.bundleID)
        let icons = CompanionApps.icons(context: context, pending: [])
        // Withhold the unconnected browser, not the editor's independent background connection.
        XCTAssertEqual(icons.map(\.id), ["editor"])
        XCTAssertEqual(icons.first?.app, editor)
        XCTAssertEqual(icons.first?.isForeground, false)
        XCTAssertFalse(icons.contains { $0.app?.bundleID == browser.bundleID })

        report([place()], to: &context)
        context.routerDisconnected()
        XCTAssertFalse(try front(context).isConnected)
    }
    func testOlderRouterShowsNoMarkAndKeepsTheComputerIcon() throws {
        var context = CompanionAppContext(foreground: editor, running: [editor])
        context.routerReported(activeApp: "editor")
        XCTAssertFalse(try front(context).isConnected)
        context.routerReported(activeApp: "computer")
        XCTAssertEqual(try front(context).id, CompanionApps.computerID)
        XCTAssertFalse(try front(context).isConnected)
    }
    func testComputerUpdatesStayOnTheComputerIcon() throws {
        let update = HubPendingDomainUpdate(domain: "computer", badge: .init(symbol: "C", label: "Computer"), count: 1)
        for app in [editor, browser] {
            var context = CompanionAppContext(foreground: app, running: [app])
            report([computer(inFront: true)], to: &context, pending: [update])
            let icons = CompanionApps.icons(context: context, pending: [update])
            XCTAssertEqual(icons.map(\.id), ["computer"])
            XCTAssertEqual(icons.first?.pending, update)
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
