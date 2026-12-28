import Foundation
#if canImport(CoreGraphics)
import CoreGraphics
#endif
import XCTest
@testable import SoftmaxCore

final class CompanionAppsTests: XCTestCase {
    private let chrome = RunningCompanionApp(bundleID: "com.google.Chrome", name: "Google Chrome", pid: 10)
    private let game = RunningCompanionApp(bundleID: "java:minecraft-client", name: "java", pid: 11)
    private let notes = RunningCompanionApp(bundleID: "com.apple.Notes", name: "Notes", pid: 12)

    private func update(_ domain: String, _ count: Int = 1) -> HubPendingDomainUpdate {
        .init(domain: domain, badge: .init(symbol: domain == "minecraft" ? "M" : "S", label: domain.capitalized), count: count)
    }
    /// Chrome and CraftMax connected.
    private func icons(_ context: CompanionAppContext, _ pending: [HubPendingDomainUpdate] = []) -> [CompanionAppIcon] {
        CompanionApps.icons(context: .init(foreground: context.foreground, running: context.running,
                                           domains: ["minecraft"], browserBundleID: "com.google.Chrome"),
                            pending: pending)
    }

    func testMindustryConnectionFocusAndUnreadClosed() {
        for bundle in ["mindustry.mac", "java:mindustry-client"] {
            let mindustry = RunningCompanionApp(bundleID: bundle, name: "java", pid: 20)
            var context = CompanionAppContext(foreground: mindustry, running: [mindustry, notes])
            XCTAssertEqual(CompanionApps.icons(context: context, pending: []).map(\.id), ["computer"])
            context.routerReported(activeApp: "mindustry")
            let front = CompanionApps.icons(context: context, pending: [])
            XCTAssertEqual(front.map(\.id), ["mindustry"])
            XCTAssertEqual(front.first?.label, "Mindustry")
            XCTAssertEqual(front.first?.isForeground, true)
            context.updateApps(from: .init(foreground: notes, running: [mindustry, notes]))
            context.routerReported(activeApp: "computer")
            let behind = CompanionApps.icons(context: context, pending: [])
            XCTAssertEqual(behind.map(\.id), ["computer", "mindustry"])
            XCTAssertEqual(behind.last?.isForeground, false)
            context.updateApps(from: .init(foreground: mindustry, running: [mindustry]))
            context.routerReported(activeApp: "computer")
            XCTAssertEqual(CompanionApps.icons(context: context, pending: []).map(\.id), ["computer"])
            let unread = CompanionApps.icons(context: context, pending: [update("mindustry", 2)])
            XCTAssertEqual(unread.map(\.id), ["mindustry"])
            XCTAssertEqual(unread.first?.unread, 2)
        }
        let closed = CompanionApps.icons(context: .init(), pending: [update("mindustry", 3)])
        XCTAssertEqual(closed.map(\.id), ["mindustry"])
        XCTAssertEqual(closed.first?.label, "Mindustry")
        XCTAssertEqual(closed.first?.unread, 3)
        XCTAssertNil(closed.first?.app)
        XCTAssertEqual(closed.first?.isForeground, false)
    }

    func testTwoOpenAppsShowBothAndSwitchingFocusSwapsTheForegroundIcon() {
        let chromeInFront = icons(.init(foreground: chrome, running: [game, chrome, notes]))
        XCTAssertEqual(chromeInFront.map(\.id), ["com.google.Chrome", "minecraft"])
        XCTAssertEqual(chromeInFront.map(\.isForeground), [true, false])
        XCTAssertEqual(chromeInFront.map(\.label), ["Google Chrome", "Minecraft"])

        let gameInFront = icons(.init(foreground: game, running: [game, chrome, notes]))
        XCTAssertEqual(gameInFront.map(\.id), ["minecraft", "com.google.Chrome"])
        XCTAssertEqual(gameInFront.map(\.isForeground), [true, false])
    }

    func testUnconnectedAppInFrontIsAComputerAndIsHiddenBehindOthers() {
        let list = icons(.init(foreground: notes, running: [notes, chrome]))
        XCTAssertEqual(list.map(\.id), [CompanionApps.computerID, "com.google.Chrome"])
        XCTAssertEqual(list[0].app, notes, "clicking the computer still opens the app in front")
        XCTAssertTrue(list[0].isForeground)
        XCTAssertEqual(icons(.init(foreground: chrome, running: [notes, chrome])).map(\.id), ["com.google.Chrome"])
        XCTAssertTrue(icons(.init()).isEmpty)
    }

    func testMinecraftAndChromeAreComputerUseUntilConnected() {
        for app in [chrome, game] {
            let context = CompanionAppContext(foreground: app, running: [chrome, game])
            XCTAssertEqual(CompanionApps.icons(context: context, pending: []).map(\.id), [CompanionApps.computerID])
        }
        // An unread update can only have come from a connection.
        let unread = CompanionApps.icons(context: .init(foreground: game, running: [game]), pending: [update("minecraft")])
        XCTAssertEqual(unread.map(\.id), ["minecraft"])
    }

    func testRouterReportsDecideWhetherTheGameIsConnected() {
        var context = CompanionAppContext(foreground: game, running: [game, chrome])
        context.routerReported(activeApp: "computer")
        XCTAssertEqual(context.domains, [])
        context.routerReported(activeApp: "minecraft")
        XCTAssertEqual(context.domains, ["minecraft"])

        context.updateApps(from: .init(foreground: chrome, running: [game, chrome]))
        context.routerReported(activeApp: "computer")
        XCTAssertEqual(context.domains, ["minecraft"], "losing focus is not losing the connection")

        context.updateApps(from: .init(foreground: game, running: [game, chrome]))
        context.routerReported(activeApp: "computer")
        XCTAssertEqual(context.domains, [])

        context.updateApps(from: .init(foreground: chrome, running: [game, chrome]))
        context.routerReported(activeApp: "computer", pending: [update("minecraft")])
        context.routerReported(activeApp: "computer")
        XCTAssertEqual(context.domains, ["minecraft"], "reading the updates must not drop the app's icon")
        context.browserBundleID = "com.google.Chrome"
        context.routerDisconnected()
        XCTAssertEqual(context.domains, [])
        XCTAssertEqual(context.browserBundleID, "com.google.Chrome", "the browser link does not go through the router")
    }

    func testUnreadUpdatesAttachToTheirAppAndSurviveItNotRunning() {
        let running = icons(.init(foreground: chrome, running: [chrome, game]), [update("minecraft", 3)])
        XCTAssertEqual(running.map(\.unread), [0, 3])
        XCTAssertEqual(running[1].app, game)

        let closed = icons(.init(foreground: chrome, running: [chrome]), [update("minecraft", 3), update("slack")])
        XCTAssertEqual(closed.map(\.id), ["com.google.Chrome", "minecraft", "slack"])
        XCTAssertNil(closed[1].app)
        XCTAssertFalse(closed[1].isForeground)

        let focused = icons(.init(foreground: game, running: [game]), [update("minecraft", 2)])
        XCTAssertEqual(focused.count, 1)
        XCTAssertEqual(focused[0].unread, 2)
        XCTAssertTrue(focused[0].isForeground)
    }

    func testDuplicateProcessesCollapseAndCapKeepsUnreadApps() {
        let second = RunningCompanionApp(bundleID: "com.mojang.minecraft", name: "Minecraft", pid: 13)
        XCTAssertEqual(icons(.init(foreground: game, running: [game, second])).map(\.id), ["minecraft"])

        let many = (0..<4).map { update("app-\($0)") }
        let capped = icons(.init(foreground: notes, running: [notes, chrome, game]), many)
        XCTAssertEqual(capped.count, CompanionApps.maxIcons)
        XCTAssertEqual(capped.dropFirst().map(\.unread), [1, 1, 1, 1])
    }

    func testForegroundIsCenteredHigherAndLargerWithOthersBesideIt() {
        let list = icons(.init(foreground: chrome, running: [chrome, game]), [update("slack"), update("notes")])
        let slots = CompanionIconLayout.slots(list)
        XCTAssertEqual(slots.count, 4)
        XCTAssertEqual(slots[0].center.x, 0)
        for slot in slots.dropFirst() {
            XCTAssertLessThan(slot.diameter, slots[0].diameter)
            XCTAssertLessThan(slot.center.y, slots[0].center.y)
        }
        XCTAssertGreaterThan(slots[1].center.x, 0)
        XCTAssertEqual(slots[2].center.x, -slots[1].center.x)
        XCTAssertGreaterThan(slots[3].center.x, slots[1].center.x)
        let half = CompanionIconLayout.rowWidth(list) / 2
        for slot in slots {
            XCTAssertLessThanOrEqual(abs(slot.center.x) + slot.diameter / 2 + CompanionIconLayout.edgePadding, half)
            XCTAssertLessThanOrEqual(slot.center.y + slot.diameter / 2 + CompanionIconLayout.edgePadding,
                                     CompanionIconLayout.rowHeight)
        }
    }

    func testIconsWithoutAForegroundAppAreCenteredAsARow() {
        let slots = CompanionIconLayout.slots(icons(.init(), [update("minecraft"), update("slack")]))
        XCTAssertEqual(slots.map(\.center.x), [-14, 14])
        XCTAssertEqual(CompanionIconLayout.rowWidth([]), 0)
    }
}
