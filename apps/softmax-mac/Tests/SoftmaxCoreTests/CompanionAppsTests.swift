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
    private func icons(_ context: CompanionAppContext, _ pending: [HubPendingDomainUpdate] = []) -> [CompanionAppIcon] {
        CompanionApps.icons(context: context, pending: pending, browserBundleIDs: ["com.google.Chrome"])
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

    func testAnyForegroundAppShowsButOtherUnrelatedAppsDoNot() {
        XCTAssertEqual(icons(.init(foreground: notes, running: [notes, chrome])).map(\.id),
                       ["com.apple.Notes", "com.google.Chrome"])
        XCTAssertEqual(icons(.init(foreground: chrome, running: [notes, chrome])).map(\.id), ["com.google.Chrome"])
        XCTAssertTrue(icons(.init()).isEmpty)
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

    func testOnlyALinkedBrowserReadsAsConnectedWhetherOrNotItIsInFront() {
        func connected(_ context: CompanionAppContext, _ ids: Set<String>) -> [String: Bool] {
            let list = CompanionApps.icons(context: context, pending: [], browserBundleIDs: ["com.google.Chrome"],
                                           connectedBundleIDs: ids)
            return Dictionary(uniqueKeysWithValues: list.map { ($0.label, $0.isConnected) })
        }
        let inFront = CompanionAppContext(foreground: chrome, running: [chrome, game])
        let behind = CompanionAppContext(foreground: notes, running: [notes, chrome])
        XCTAssertEqual(connected(inFront, []), ["Google Chrome": false, "Minecraft": false], "running is not connected")
        XCTAssertEqual(connected(inFront, [chrome.bundleID]), ["Google Chrome": true, "Minecraft": false])
        XCTAssertEqual(connected(behind, [chrome.bundleID]), ["Google Chrome": true, "Notes": false])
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
