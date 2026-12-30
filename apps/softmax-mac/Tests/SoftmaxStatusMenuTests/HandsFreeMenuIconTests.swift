import AppKit
import SoftmaxCore
import XCTest
@testable import Softmax

@MainActor
private final class MenuIconStore: HubStore {
    func loadKey() throws -> Data? { Data(repeating: 1, count: 32) }
    func saveKey(_ value: Data) throws { XCTFail("Unexpected identity write") }
    func deleteKey() throws { XCTFail("Unexpected identity deletion") }
    func loadHub() throws -> HubPairing? { nil }
    func saveHub(_ value: HubPairing?) throws { XCTFail("Unexpected pairing write") }
}

@MainActor
private final class MenuIconLink: HubLink {
    private var event: ((HubLinkEvent) -> Void)?
    func start(key: Data, event: @escaping (HubLinkEvent) -> Void) throws {
        self.event = event
        event(.ready(device: String(repeating: "b", count: 64)))
    }
    func connect(_ pairing: HubPairing) throws { event?(.connected) }
    func stop() { event = nil }
}

@MainActor
final class HandsFreeMenuIconTests: XCTestCase {
    func testReadyLiveMicrophoneMutedReadyRestoresCachedIcon() throws {
        let connection = HubConnection(account: HubAccount(store: MenuIconStore()), link: MenuIconLink())
        connection.setLocalManagedPairing(try HubPairing.parse("""
            {"name":"Fixture router","hub":"\(String(repeating: "a", count: 64))","addresses":[]}
            """))
        connection.start()
        defer { connection.stop() }
        let model = ShellModel(testing: true, testingHubConnection: connection)
        defer { model.shutdownOverlayIfInitialized() }
        // Provide a named asset when the unit-test bundle does not load app resources.
        let fixture = NSImage(size: NSSize(width: 18, height: 18), flipped: false) { rect in
            NSColor.black.setFill()
            rect.fill()
            return true
        }
        let installedFixture = NSImage(named: "menu-idle") == nil
        if installedFixture { XCTAssertTrue(fixture.setName("menu-idle")) }
        defer { if installedFixture { fixture.setName(nil) } }
        let owner = SoftmaxStatusMenu(model: model, summonCoglet: {}, settings: {},
            about: {}, quit: {}, searchCommands: {}, dismissOverlay: {})
        defer { owner.removeSnapshotStatusItem() }
        let button = try XCTUnwrap(owner.statusItem.button)
        XCTAssertEqual(model.menuPresentation, .idle)
        let ready = try XCTUnwrap(button.image)
        let readyBytes = try XCTUnwrap(ready.tiffRepresentation)

        model.handsFreeLive = true
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.05))
        let live = try XCTUnwrap(button.image)
        XCTAssertFalse(live === ready)
        XCTAssertTrue(button.toolTip?.contains("microphone live") == true)
        XCTAssertEqual(model.menuPresentation, .idle, "no activity transition invalidates the cache")

        model.handsFreeLive = false
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.05))
        XCTAssertEqual(model.menuPresentation, .idle)
        let muted = try XCTUnwrap(button.image)
        XCTAssertFalse(muted === live, "mute must replace mic.fill even when Ready is unchanged")
        XCTAssertEqual(muted.tiffRepresentation, readyBytes)
        XCTAssertFalse(button.toolTip?.contains("microphone live") == true)
    }
}
