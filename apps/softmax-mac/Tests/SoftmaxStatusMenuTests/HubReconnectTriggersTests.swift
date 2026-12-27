import AppKit
import XCTest
@testable import SoftmaxCore
@testable import Softmax

@MainActor
private final class WakeHubStore: HubStore {
    let pairing: HubPairing
    init(_ pairing: HubPairing) { self.pairing = pairing }
    func loadKey() throws -> Data? { Data(repeating: 1, count: 32) }
    func saveKey(_ value: Data) throws { XCTFail("Unexpected identity write") }
    func deleteKey() throws { XCTFail("Unexpected identity deletion") }
    func loadHub() throws -> HubPairing? { pairing }
    func saveHub(_ value: HubPairing?) throws {}
}

@MainActor
private final class WakeHubLink: HubLink {
    private(set) var event: ((HubLinkEvent) -> Void)?
    private(set) var connects = 0
    func start(key: Data, event: @escaping (HubLinkEvent) -> Void) throws { self.event = event }
    func connect(_ pairing: HubPairing) throws { connects += 1 }
    func stop() { event = nil }
}

/// Waking the Mac and getting the network back must not wait for the backoff timer.
@MainActor
final class HubReconnectTriggersTests: XCTestCase {
    private func offlineRouter() throws -> (HubConnection, WakeHubLink) {
        let pairing = try HubPairing.parse("""
            {"name":"Test router","hub":"\(String(repeating: "a", count: 64))","addresses":[]}
            """)
        let link = WakeHubLink()
        let connection = HubConnection(account: HubAccount(store: WakeHubStore(pairing)), link: link)
        connection.start()
        link.event?(.ready(device: String(repeating: "b", count: 64)))
        link.event?(.offline)
        XCTAssertEqual(connection.state, .offline)
        XCTAssertEqual(link.connects, 1)
        return (connection, link)
    }

    func testWakeRetriesAtOnce() throws {
        let (connection, link) = try offlineRouter()
        defer { connection.stop() }
        let center = NotificationCenter()
        let triggers = HubReconnectTriggers(connection: connection, wakeCenter: center)
        center.post(name: NSWorkspace.didWakeNotification, object: nil)
        XCTAssertEqual(link.connects, 2)
        XCTAssertEqual(connection.state, .connecting)
        withExtendedLifetime(triggers) {}
    }

    func testOnlyAReturningNetworkRetries() throws {
        let (connection, link) = try offlineRouter()
        defer { connection.stop() }
        let triggers = HubReconnectTriggers(connection: connection, wakeCenter: NotificationCenter())
        triggers.pathChanged(satisfied: true)
        triggers.pathChanged(satisfied: true)
        triggers.pathChanged(satisfied: false)
        XCTAssertEqual(link.connects, 1)
        triggers.pathChanged(satisfied: true)
        XCTAssertEqual(link.connects, 2)
    }

    func testTestingShellWatchesNothing() {
        let model = ShellModel(testing: true)
        model.configureHub()
        XCTAssertNil(model.hubReconnectTriggers)
    }
}
