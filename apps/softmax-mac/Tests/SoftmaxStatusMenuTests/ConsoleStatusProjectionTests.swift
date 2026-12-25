import XCTest
@testable import SoftmaxCore
@testable import Softmax

@MainActor
private final class StatusHubStore: HubStore {
    func loadKey() throws -> Data? { Data(repeating: 1, count: 32) }
    func saveKey(_ value: Data) throws { XCTFail("Unexpected identity write") }
    func deleteKey() throws { XCTFail("Unexpected identity deletion") }
    func loadHub() throws -> HubPairing? { nil }
    func saveHub(_ value: HubPairing?) throws { XCTFail("Managed pairing must not be persisted") }
}

/// Stays in `connecting` until the test emits the next link event.
@MainActor
private final class StatusHubLink: HubLink {
    private(set) var event: ((HubLinkEvent) -> Void)?
    func start(key: Data, event: @escaping (HubLinkEvent) -> Void) throws {
        self.event = event
        event(.ready(device: String(repeating: "b", count: 64)))
    }
    func connect(_ pairing: HubPairing) throws {}
    func stop() { event = nil }
}

/// The hub and voice nodes must not claim more than the app's current state.
@MainActor
final class ConsoleStatusProjectionTests: XCTestCase {
    private func find(_ id: String, in node: [String: Any]) -> [String: Any]? {
        if node["id"] as? String == id { return node }
        for child in node["children"] as? [[String: Any]] ?? [] {
            if let found = find(id, in: child) { return found }
        }
        return nil
    }

    private func assertHub(_ model: ShellModel, _ status: String, _ subtitle: String,
                           file: StaticString = #filePath, line: UInt = #line) throws {
        let snapshot = ConsoleSnapshotBuilder.build(model: model)
        let substrates = try XCTUnwrap(snapshot["substrates"] as? [[String: Any]], file: file, line: line)
        let hub = try XCTUnwrap(substrates.first { $0["id"] as? String == "sub.hub" }, file: file, line: line)
        XCTAssertEqual(hub["status"] as? String, status, file: file, line: line)
        XCTAssertEqual(hub["subtitle"] as? String, subtitle, file: file, line: line)
    }

    func testHubNodeWithoutAConnectionObject() throws {
        try assertHub(ShellModel(testing: true), "idle", "not started")
    }

    func testHubNodeFollowsTheConnectionState() throws {
        let link = StatusHubLink()
        let connection = HubConnection(account: HubAccount(store: StatusHubStore()), link: link)
        let model = ShellModel(testing: true, testingHubConnection: connection)
        defer { connection.stop() }
        XCTAssertEqual(connection.state, .offline)
        try assertHub(model, "idle", "offline")

        connection.setLocalManagedPairing(try HubPairing.parse("""
            {"name":"Local router","hub":"\(String(repeating: "a", count: 64))","addresses":[]}
            """))
        connection.start()
        XCTAssertEqual(connection.state, .connecting)
        try assertHub(model, "idle", "connecting")

        link.event?(.connected)
        XCTAssertEqual(connection.state, .connected)
        try assertHub(model, "healthy", "connected")

        link.event?(.offline)
        XCTAssertEqual(connection.state, .offline)
        try assertHub(model, "idle", "offline")
    }

    func testFaceNodeRunsOnlyDuringAVoiceTurn() throws {
        let expected: [AppState: String] = [
            .onboarding: "idle", .idle: "healthy", .listening: "running", .thinking: "running",
            .speaking: "running", .offline: "idle", .error: "error",
        ]
        let model = ShellModel(testing: true)
        for talk in AppState.allCases {
            model.talkState = talk
            let snapshot = ConsoleSnapshotBuilder.build(model: model)
            let root = try XCTUnwrap(snapshot["root"] as? [String: Any])
            let face = try XCTUnwrap(find("surface.face", in: root))
            XCTAssertEqual(face["status"] as? String, expected[talk], talk.rawValue)
            XCTAssertEqual(face["subtitle"] as? String,
                           "\(model.activeVoiceRoute.rawValue) · \(talk.rawValue)", talk.rawValue)
        }
    }
}
