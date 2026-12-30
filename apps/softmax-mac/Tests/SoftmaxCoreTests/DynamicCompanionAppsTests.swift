import XCTest
@testable import SoftmaxCore

final class DynamicCompanionAppsTests: XCTestCase {
    private let companion = RunningCompanionApp(bundleID: "com.daveey.voice-control", name: "Baby Bear", pid: 21)
    private let notes = RunningCompanionApp(bundleID: "com.apple.Notes", name: "Notes", pid: 22)
    private let pending = HubPendingDomainUpdate(
        domain: "babybear", badge: .init(symbol: "B", label: "Baby Bear"), count: 3)

    func testDynamicAttachmentFocusUnreadAndDetachment() throws {
        XCTAssertNil(CompanionApps.domain(bundleID: companion.bundleID), "no app-specific hardcoding")
        var context = CompanionAppContext(foreground: companion, running: [companion, notes])
        XCTAssertEqual(CompanionApps.icons(context: context, pending: []).map(\.id), ["computer"])

        context.routerReported(activeApp: "babybear", pending: [pending])
        XCTAssertEqual(context.domainByBundleID, [companion.bundleID: "babybear"])
        XCTAssertEqual(context.domains, ["babybear"])
        let front = try XCTUnwrap(CompanionApps.icons(context: context, pending: [pending]).first)
        XCTAssertEqual(front.id, "babybear")
        XCTAssertEqual(front.app, companion, "the overlay receives the native app identity, not a computer tile")
        XCTAssertEqual(front.label, "Baby Bear")
        XCTAssertTrue(front.isForeground)
        XCTAssertEqual(front.unread, 3)

        context.updateApps(from: .init(foreground: notes, running: [companion, notes]))
        context.routerReported(activeApp: "computer")
        let behind = CompanionApps.icons(context: context, pending: [pending])
        XCTAssertEqual(behind.map(\.id), ["computer", "babybear"])
        XCTAssertEqual(behind.last?.app, companion)
        XCTAssertEqual(behind.last?.unread, 3)
        XCTAssertEqual(behind.last?.isForeground, false)
        XCTAssertEqual(CompanionApps.icons(context: context, pending: []).map(\.id), ["computer", "babybear"],
                       "reading an update and losing focus must preserve the mapping")

        context.updateApps(from: .init(foreground: companion, running: [companion, notes]))
        context.routerReported(activeApp: "computer")
        XCTAssertTrue(context.domainByBundleID.isEmpty)
        XCTAssertTrue(context.domains.isEmpty)
        XCTAssertEqual(CompanionApps.icons(context: context, pending: []).map(\.id), ["computer"])
        let detached = CompanionApps.icons(context: context, pending: [pending])
        XCTAssertEqual(detached.map(\.id), ["computer", "babybear"])
        XCTAssertNil(detached.last?.app, "an unread domain no longer claims the detached app's icon")
        XCTAssertEqual(detached.last?.unread, 3)
    }

    func testLateReportAboutThePreviousAppKeepsTheCompanionConnected() {
        var context = CompanionAppContext(foreground: companion, running: [companion, notes])
        context.routerReported(activeApp: "babybear")
        context.updateApps(from: .init(foreground: notes, running: [companion, notes]))
        context.routerReported(activeApp: "babybear") // Sent before the router saw the switch.
        context.routerReported(activeApp: "computer")
        XCTAssertEqual(context.domainByBundleID, [companion.bundleID: "babybear"])
        XCTAssertEqual(context.domains, ["babybear"])
        XCTAssertEqual(CompanionApps.icons(context: context, pending: []).map(\.id), ["computer", "babybear"])
    }

    func testReportAboutAFacelessAgentLeavesTheAppInFrontAlone() {
        var context = CompanionAppContext(foreground: companion, running: [companion])
        context.routerTold(bundleID: companion.bundleID)
        context.routerReported(activeApp: "babybear")
        context.routerTold(bundleID: "com.apple.Spotlight")
        context.routerReported(activeApp: "computer")
        context.routerReported(activeApp: "other")
        XCTAssertEqual(context.domainByBundleID, [companion.bundleID: "babybear"])
        XCTAssertEqual(CompanionApps.icons(context: context, pending: []).map(\.id), ["babybear"])

        context.routerTold(bundleID: companion.bundleID)
        context.routerTold(bundleID: "com.softmax.app.dev") // The router ignores Softmax too.
        XCTAssertEqual(context.routerBundleID, companion.bundleID)
        context.routerReported(activeApp: "computer")
        XCTAssertTrue(context.domainByBundleID.isEmpty)
        XCTAssertEqual(CompanionApps.icons(context: context, pending: []).map(\.id), ["computer"])
    }

    func testDisconnectClearsDynamicMappingButPreservesBrowserConnection() {
        var context = CompanionAppContext(foreground: companion, running: [companion],
                                          browserBundleID: "com.google.Chrome")
        context.routerReported(activeApp: "babybear")
        context.routerDisconnected()
        XCTAssertTrue(context.domains.isEmpty)
        XCTAssertTrue(context.domainByBundleID.isEmpty)
        XCTAssertEqual(context.browserBundleID, "com.google.Chrome")
        XCTAssertEqual(CompanionApps.icons(context: context, pending: []).map(\.id), ["computer"])
        context.routerReported(activeApp: "babybear")
        XCTAssertEqual(CompanionApps.icons(context: context, pending: []).first?.app, companion)
        XCTAssertEqual(CompanionApps.icons(context: context, pending: []).first?.id, "babybear")
    }

    func testReportWithoutForegroundDoesNotInventAMapping() {
        var context = CompanionAppContext(running: [companion])
        context.routerReported(activeApp: "babybear", pending: [pending])
        XCTAssertEqual(context.domains, ["babybear"])
        XCTAssertTrue(context.domainByBundleID.isEmpty)
        let icons = CompanionApps.icons(context: context, pending: [pending])
        XCTAssertEqual(icons.map(\.id), ["babybear"])
        XCTAssertNil(icons.first?.app)
    }

    func testRouterMappingTakesPrecedenceOverLegacyBundleRule() {
        let app = RunningCompanionApp(bundleID: "mindustry.mac", name: "Companion", pid: 23)
        var context = CompanionAppContext(foreground: app, running: [app])
        context.routerReported(activeApp: "custom-domain")
        XCTAssertEqual(CompanionApps.icons(context: context, pending: []).map(\.id), ["custom-domain"])
        context.routerReported(activeApp: "computer")
        XCTAssertTrue(context.domainByBundleID.isEmpty)
        XCTAssertTrue(context.domains.isEmpty)
        XCTAssertEqual(CompanionApps.icons(context: context, pending: []).map(\.id), ["computer"])
    }
}
