import XCTest
@testable import SoftmaxCore
@testable import Softmax

@MainActor
private final class PairedHubStore: HubStore {
    let pairing: HubPairing
    init(_ pairing: HubPairing) { self.pairing = pairing }
    func loadKey() throws -> Data? { Data(repeating: 1, count: 32) }
    func saveKey(_ value: Data) throws { XCTFail("Unexpected identity write") }
    func deleteKey() throws { XCTFail("Unexpected identity deletion") }
    func loadHub() throws -> HubPairing? { pairing }
    func saveHub(_ value: HubPairing?) throws {}
}

@MainActor
private final class ScriptedHubLink: HubLink {
    private(set) var event: ((HubLinkEvent) -> Void)?
    func start(key: Data, event: @escaping (HubLinkEvent) -> Void) throws {
        self.event = event
        event(.ready(device: String(repeating: "b", count: 64)))
    }
    func connect(_ pairing: HubPairing) throws {}
    func stop() { event = nil }
}

/// A failed Reconnect router must not stay in Needs attention once the router connects.
@MainActor
final class RouterReconnectionAttentionTests: XCTestCase {
    private func offlineRouter() throws -> (ShellModel, HubConnection, ScriptedHubLink) {
        let pairing = try HubPairing.parse("""
            {"name":"Test router","hub":"\(String(repeating: "a", count: 64))","addresses":[]}
            """)
        let link = ScriptedHubLink()
        let connection = HubConnection(account: HubAccount(store: PairedHubStore(pairing)), link: link)
        let model = ShellModel(testing: true, testingHubConnection: connection)
        // `configureHub` does nothing in a testing shell; install the handler it installs.
        connection.changed = { [weak model, weak connection] in model?.hubConnectionChanged(connection) }
        connection.start()
        link.event?(.offline)
        XCTAssertEqual(connection.state, .offline)
        return (model, connection, link)
    }

    func testConnectingDropsTheReconnectionFailure() throws {
        let (model, connection, link) = try offlineRouter()
        defer { connection.stop() }
        model.message = ShellModel.routerReconnectionFailure

        link.event?(.offline)
        XCTAssertEqual(model.attentionMessage, ShellModel.routerReconnectionFailure)

        link.event?(.connected)
        XCTAssertEqual(connection.state, .connected)
        XCTAssertNil(model.message)
        XCTAssertNil(model.attentionMessage)
    }

    func testConnectingKeepsAnotherMessage() throws {
        let (model, connection, link) = try offlineRouter()
        defer { connection.stop() }
        model.message = "Launch at login: not permitted"

        link.event?(.connected)
        XCTAssertEqual(connection.state, .connected)
        XCTAssertEqual(model.attentionMessage, "Launch at login: not permitted")
    }
}
