import Darwin
import Foundation
import SoftmaxRuntime
import XCTest
@testable import SoftmaxCore
@testable import Softmax

@MainActor
private final class RestartStore: HubStore {
    let paired: HubPairing?
    init(paired: HubPairing? = nil) { self.paired = paired }
    func loadKey() throws -> Data? { Data(repeating: 1, count: 32) }
    func saveKey(_ value: Data) throws { XCTFail("Unexpected identity write") }
    func deleteKey() throws { XCTFail("Unexpected identity deletion") }
    func loadHub() throws -> HubPairing? { paired }
    func saveHub(_ value: HubPairing?) throws {}
}

@MainActor
private final class RestartLink: ConversationHubLink {
    let conversationSupported: Bool
    let domainUpdatesSupported = false
    var onConversation: ((HubConversationEvent) -> Void)?
    private var event: ((HubLinkEvent) -> Void)?
    init(conversationSupported: Bool) { self.conversationSupported = conversationSupported }
    func start(key: Data, event: @escaping (HubLinkEvent) -> Void) throws {
        self.event = event
        event(.ready(device: String(repeating: "b", count: 64)))
    }
    func connect(_ pairing: HubPairing) throws { event?(.connected) }
    func stop() { event = nil }
    func conversationTurn(text: String, turnID: String, source: ConversationSource) throws {}
    func conversationCancel(turnID: String) throws {}
    func replyModeChanged(audio: Bool) throws {}
    func consumeDomainUpdates(domain: String, turnID: String) throws {}
    func dismissDomainUpdates(domain: String, ids: [String]) throws {}
}

/// Settings > Restart runtime follows the conversation route. The runtime directory is
/// empty, so a boot ends in `.error`, as on a Mac with no installed runtime.
@MainActor
final class RuntimeRestartTests: XCTestCase {
    private let directory = URL(fileURLWithPath: NSTemporaryDirectory())
        .appendingPathComponent("rr-" + UUID().uuidString.prefix(8))

    /// A boot creates the log folder. Stopping does not.
    private var booted: Bool {
        FileManager.default.fileExists(atPath: directory.appendingPathComponent("logs").path)
    }

    private func pairing() throws -> HubPairing {
        try HubPairing.parse("""
            {"name":"Local router","hub":"\(String(repeating: "a", count: 64))","addresses":[]}
            """)
    }

    private func clearOverlays(_ model: ShellModel) async -> String? {
        let call: [String: Any] = ["capability": "overlay.clear", "arguments": [String: Any]()]
        return await model.performComputerCall(call)["error"] as? String
    }

    func testRestartWithBundledRouterLeavesRuntimeStoppedAndRegistersComputerTools() async throws {
        let server = try ComputerTestSocket()
        defer { server.close() }
        let connection = HubConnection(account: HubAccount(store: RestartStore()),
                                       link: RestartLink(conversationSupported: true))
        connection.setLocalManagedPairing(try pairing())
        connection.start()
        defer { connection.stop() }
        let runtime = RuntimeHost(directory: directory)
        let model = ShellModel(testing: true, testingHubConnection: connection, testingRuntime: runtime)
        model.localHubSupervisor = CogentHubSupervisor(executable: directory.appendingPathComponent("no-hub"), root: server.root)
        let bridge = ComputerDomainBridge { _ in .init(value: [:]) }
        model.computerBridge = bridge
        defer {
            bridge.stop(); model.shutdownOverlayIfInitialized()
            try? FileManager.default.removeItem(at: directory)
        }
        XCTAssertEqual(connection.conversationDestination, .remote)
        let device = String(repeating: "b", count: 64)

        await model.restartRuntime()
        XCTAssertEqual(runtime.state, .stopped)
        XCTAssertFalse(booted, "the local runtime must not be booted beside a router")
        let first = try await server.acceptRegistration(device: device)
        defer { Darwin.close(first) }
        let accepted = await clearOverlays(model)
        XCTAssertNil(accepted)

        // A runtime left in error refuses every call until Restart stops it.
        await runtime.restart()
        XCTAssertEqual(runtime.state, .error)
        let refused = await clearOverlays(model)
        XCTAssertEqual(refused, "Unavailable")

        await model.restartRuntime()
        XCTAssertEqual(runtime.state, .stopped)
        let second = try await server.acceptRegistration(device: device)
        defer { Darwin.close(second) }
        let recovered = await clearOverlays(model)
        XCTAssertNil(recovered)
    }

    func testRestartWithPairedRouterLeavesRuntimeStopped() async throws {
        let connection = HubConnection(account: HubAccount(store: RestartStore(paired: try pairing())),
                                       link: RestartLink(conversationSupported: true))
        connection.start()
        defer { connection.stop() }
        let runtime = RuntimeHost(directory: directory)
        let model = ShellModel(testing: true, testingHubConnection: connection, testingRuntime: runtime)
        defer { model.shutdownOverlayIfInitialized(); try? FileManager.default.removeItem(at: directory) }
        XCTAssertEqual(connection.conversationDestination, .remote)

        await model.restartRuntime()
        XCTAssertEqual(runtime.state, .stopped)
        XCTAssertFalse(booted)
    }

    func testRestartWithLocalDestinationStillRestartsRuntime() async throws {
        let connection = HubConnection(account: HubAccount(store: RestartStore()),
                                       link: RestartLink(conversationSupported: false))
        connection.setLocalManagedPairing(try pairing())
        connection.start()
        defer { connection.stop(); try? FileManager.default.removeItem(at: directory) }
        let runtime = RuntimeHost(directory: directory)
        let model = ShellModel(testing: true, testingHubConnection: connection, testingRuntime: runtime)
        XCTAssertEqual(connection.conversationDestination, .local)

        await model.restartRuntime()
        XCTAssertTrue(booted)
        XCTAssertEqual(runtime.state, .error, "nothing is installed in the empty directory")
    }
}
