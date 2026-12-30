import XCTest
@testable import SoftmaxCore

/// An app of the person that answered through Cogora (ADR-0072).
final class RuntimeAppPresenceTests: XCTestCase {
    private let notes = RunningCompanionApp(bundleID: "com.example.Notes", name: "Notes", pid: 7)
    private let other = RunningCompanionApp(bundleID: "com.apple.finder", name: "Finder", pid: 8)
    private let computer = HubPlace(id: "app:computer", name: "Computer", icon: nil, inFront: false)
    private let record = HubPlace(id: "app:runtime:com.example.Notes", name: "Notes", icon: nil, inFront: true)

    private func icons(_ context: CompanionAppContext) -> [CompanionAppIcon] {
        CompanionApps.icons(context: context, pending: [])
    }

    private func connected() -> CompanionAppContext {
        var context = CompanionAppContext(foreground: notes, running: [notes, other])
        context.routerReported(places: [computer, record])
        return context
    }

    func testConnectedShowsTheAppByName() {
        let shown = icons(connected())
        XCTAssertEqual(shown.map(\.label), ["Notes"])
        XCTAssertEqual(shown.first?.app, notes)
        XCTAssertEqual(shown.first?.isConnected, true)
    }

    func testDisconnectedGoesBackToComputerUse() {
        var context = connected()
        context.routerReported(places: [computer])
        XCTAssertEqual(icons(context).map(\.id), [CompanionApps.computerID])
    }

    func testAnotherAppInFrontForgetsIt() {
        var context = connected()
        context.updateApps(from: .init(foreground: other, running: [notes, other]))
        context.routerReported(places: [computer])
        XCTAssertEqual(icons(context).map(\.id), [CompanionApps.computerID])
    }

    func testUnreachableRouterKeepsNothing() {
        var context = connected()
        context.routerDisconnected()
        XCTAssertFalse(icons(context).contains(where: \.isConnected))
    }
}
