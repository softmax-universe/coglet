import Combine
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
    var refusesConnect = false
    func start(key: Data, event: @escaping (HubLinkEvent) -> Void) throws {
        self.event = event
        event(.ready(device: String(repeating: "b", count: 64)))
    }
    func connect(_ pairing: HubPairing) throws { if refusesConnect { throw HubError.unavailable } }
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

    private func assertHub(_ model: ShellModel, _ status: String, _ subtitle: String, reason: String? = nil,
                           file: StaticString = #filePath, line: UInt = #line) throws {
        let snapshot = ConsoleSnapshotBuilder.build(model: model)
        let substrates = try XCTUnwrap(snapshot["substrates"] as? [[String: Any]], file: file, line: line)
        let hub = try XCTUnwrap(substrates.first { $0["id"] as? String == "sub.hub" }, file: file, line: line)
        XCTAssertEqual(hub["status"] as? String, status, file: file, line: line)
        XCTAssertEqual(hub["subtitle"] as? String, subtitle, file: file, line: line)
        let what = "Managed Coglet router & peering hub connection."
        XCTAssertEqual(hub["description"] as? String, reason.map { "\($0) · \(what)" } ?? what,
                       file: file, line: line)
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

    func testHubNodeSaysWhyItIsNotConnected() throws {
        let link = StatusHubLink()
        link.refusesConnect = true
        let connection = HubConnection(account: HubAccount(store: StatusHubStore()), link: link)
        let model = ShellModel(testing: true, testingHubConnection: connection)
        defer { connection.stop() }
        connection.setLocalManagedPairing(try HubPairing.parse("""
            {"name":"Local router","hub":"\(String(repeating: "a", count: 64))","addresses":[]}
            """))
        connection.start()
        let refused = "Could not contact the hub."
        XCTAssertEqual(connection.errorMessage, refused)
        try assertHub(model, "idle", "offline · \(refused)", reason: refused)

        link.event?(.failed)
        let stopped = "Hub connection stopped. Retrying…"
        XCTAssertEqual(connection.errorMessage, stopped)
        try assertHub(model, "idle", "offline · \(stopped)", reason: stopped)
    }

    func testMCPNodeSaysWhyItIsOff() throws {
        let model = ShellModel(testing: true)
        func assertMCP(_ text: String, file: StaticString = #filePath, line: UInt = #line) throws {
            let snapshot = ConsoleSnapshotBuilder.build(model: model)
            let root = try XCTUnwrap(snapshot["root"] as? [String: Any], file: file, line: line)
            let node = try XCTUnwrap(find("surface.mcp", in: root), file: file, line: line)
            XCTAssertEqual(node["status"] as? String, "idle", file: file, line: line)
            XCTAssertEqual(node["subtitle"] as? String, text, file: file, line: line)
            XCTAssertEqual(node["description"] as? String, "\(text) · Sandboxed SoftmaxMCPHost adapter.",
                           file: file, line: line)
        }

        try assertMCP("Off — local MCP is disabled")
        // The test runner is not the signed app, so the installation check fails.
        model.mcpSettings.loadReviewInventory()
        try assertMCP("Off — a signed app and a pinned MCP runtime installation are required")
    }

    func testScreenNodeNeedsBothTheOptInAndThePermission() {
        let cases: [(Bool, String, String, String)] = [
            (false, "granted", "idle", "capture off · permission: granted"),
            (false, "notGranted", "idle", "capture off · permission: notGranted"),
            (true, "granted", "healthy", "capture on · permission: granted"),
            (true, "notGranted", "idle", "capture on · permission: notGranted"),
            (true, "unknown", "idle", "capture on · permission: unknown"),
        ]
        for (enabled, permission, status, subtitle) in cases {
            let node = ConsoleSnapshotBuilder.screenNode(captureEnabled: enabled, permission: permission)
            XCTAssertEqual(node.status, status, subtitle)
            XCTAssertEqual(node.subtitle, subtitle)
        }
    }

    func testScreenNodeFollowsTheAdapterThroughToggleAndTeardown() async throws {
        let model = ShellModel(testing: true)
        func assertScreen(_ enabled: Bool, file: StaticString = #filePath, line: UInt = #line) async throws {
            for _ in 0..<200 where model.screenCaptureEnabled != enabled {
                try await Task.sleep(for: .milliseconds(10))
            }
            let snapshot = ConsoleSnapshotBuilder.build(model: model)
            let root = try XCTUnwrap(snapshot["root"] as? [String: Any], file: file, line: line)
            let screen = try XCTUnwrap(find("surface.screen", in: root), file: file, line: line)
            // A testing shell never reads the real permission, so it cannot be healthy here.
            XCTAssertEqual(screen["status"] as? String, "idle", file: file, line: line)
            XCTAssertEqual(screen["subtitle"] as? String,
                           "capture \(enabled ? "on" : "off") · permission: unknown", file: file, line: line)
        }

        model.observeScreenCapture()
        try await assertScreen(false)

        // The open Console pushes a new snapshot on the model's change notification.
        var changes = 0
        let observation = model.objectWillChange.sink { _ in changes += 1 }
        defer { observation.cancel() }

        await model.screenAdapter.setCaptureEnabled(true)
        try await assertScreen(true)
        XCTAssertGreaterThan(changes, 0)

        changes = 0
        await model.screenAdapter.setCaptureEnabled(false)
        try await assertScreen(false)
        XCTAssertGreaterThan(changes, 0)

        await model.screenAdapter.setCaptureEnabled(true)
        try await assertScreen(true)
        changes = 0
        await model.screenAdapter.shutdown()
        try await assertScreen(false)
        XCTAssertGreaterThan(changes, 0)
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
