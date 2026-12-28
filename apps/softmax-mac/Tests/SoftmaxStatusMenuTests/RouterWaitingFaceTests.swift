import FaceMac
import XCTest
@testable import SoftmaxCore
@testable import Softmax

@MainActor
private final class WaitingFaceStore: HubStore {
    func loadKey() throws -> Data? { Data(repeating: 1, count: 32) }
    func saveKey(_ value: Data) throws { XCTFail("Unexpected identity write") }
    func deleteKey() throws { XCTFail("Unexpected identity deletion") }
    func loadHub() throws -> HubPairing? { nil }
    func saveHub(_ value: HubPairing?) throws { XCTFail("Managed pairing must not be persisted") }
}

@MainActor
private final class WaitingFaceLink: ConversationHubLink {
    let conversationSupported = true
    var onConversation: ((HubConversationEvent) -> Void)?
    private var event: ((HubLinkEvent) -> Void)?
    private(set) var turnIDs: [String] = []
    func start(key: Data, event: @escaping (HubLinkEvent) -> Void) throws {
        self.event = event
        event(.ready(device: String(repeating: "b", count: 64)))
    }
    func connect(_ pairing: HubPairing) throws { event?(.connected) }
    func stop() { event = nil }
    func conversationTurn(text: String, turnID: String, source: ConversationSource) throws { turnIDs.append(turnID) }
    func conversationCancel(turnID: String) throws {}
}

/// Babybear shows thinking from the moment a turn goes to the paired router until it answers.
@MainActor
final class RouterWaitingFaceTests: XCTestCase {
    private func pairedShell() throws -> (ShellModel, HubConnection, WaitingFaceLink) {
        let link = WaitingFaceLink()
        let connection = HubConnection(account: HubAccount(store: WaitingFaceStore()), link: link)
        connection.setLocalManagedPairing(try HubPairing.parse("""
            {"name":"Local router","hub":"\(String(repeating: "a", count: 64))","addresses":[]}
            """))
        connection.start()
        let model = ShellModel(testing: true, testingHubConnection: connection)
        // Past onboarding, or a turn the router starts would be turned away.
        var machine = AppStateMachine(onboardingComplete: true)
        machine.send(.hubConnected)
        model.machine = machine
        return (model, connection, link)
    }

    private func send(_ model: ShellModel, _ link: WaitingFaceLink) async throws -> String {
        let sent = await model.submitText("find a lamp")
        XCTAssertTrue(sent)
        return try XCTUnwrap(link.turnIDs.last)
    }

    func testTypedTurnThinksUntilWordsArrive() async throws {
        let (model, connection, link) = try pairedShell()
        defer { connection.stop() }
        let host = model.faceHost
        let turn = try await send(model, link)
        XCTAssertEqual(host.driver.state, .thinking)
        host.updateFromShell()
        XCTAssertEqual(host.driver.state, .thinking, "a later refresh keeps it")
        link.onConversation?(.mood(turn: turn, name: "happy", intensity: 500, durationMS: 1000))
        XCTAssertEqual(host.driver.state, .thinking, "a mood is neither speech nor words")
        link.onConversation?(.speech(turn: turn, text: "Nothing today.", chunk: 0, final: false))
        XCTAssertNotNil(host.hubConversation.turn)
        XCTAssertEqual(host.driver.state, .idle)
    }

    func testVoiceTurnThinksAfterSpeechInputFinishesUntilTheReply() async throws {
        let (model, connection, link) = try pairedShell()
        defer { connection.stop() }
        let host = model.faceHost
        let voice = AppRealtimeVoice(shell: model)
        defer { voice.close() }
        model.talkState = .thinking
        model.ptt.setState(.thinking)
        voice.session.onTranscript?("find a lamp", model.ptt.operationID)
        for _ in 0..<100 where model.ptt.state != .idle { try await Task.sleep(for: .milliseconds(10)) }
        XCTAssertEqual(model.ptt.state, .idle)
        // What PushToTalk's change handler does in the running app.
        model.talkState = model.ptt.state
        host.updateFromShell()
        XCTAssertEqual(host.driver.state, .thinking)
        let turn = try XCTUnwrap(link.turnIDs.last)
        // Replies are text in an isolated shell, so audio is not played.
        link.onConversation?(.audio(turn: turn, chunk: 0, seq: 0,
            frames: [PCMFrame(samples: [0.1], sampleRate: 24_000, timestamp: 0)], finalAudio: false, final: false))
        XCTAssertEqual(host.driver.state, .idle)
    }

    func testListeningAndSpeakingWinOverWaiting() async throws {
        let (model, connection, link) = try pairedShell()
        defer { connection.stop() }
        let host = model.faceHost
        _ = try await send(model, link)
        model.talkState = .listening
        host.updateFromShell()
        XCTAssertEqual(host.driver.state, .listening(level: 0))
        model.talkState = .idle
        _ = host.beginSpeech()
        host.speech.tick()
        host.updateFromShell()
        XCTAssertEqual(host.driver.state, .speaking(level: 0))
        host.stopRealtime()
        XCTAssertEqual(host.driver.state, .thinking, "other playback ended and the turn still waits")
        host.stopRuntimeOutput()
        XCTAssertEqual(host.driver.state, .thinking)
    }

    func testCancelFailureCompletionAndDisconnectReturnToIdle() async throws {
        let (model, connection, link) = try pairedShell()
        defer { connection.stop() }
        connection.changed = { [weak model, weak connection] in model?.hubConnectionChanged(connection) }
        let host = model.faceHost

        _ = try await send(model, link)
        host.cancel()
        XCTAssertEqual(host.driver.state, .idle, "Escape")

        let failed = try await send(model, link)
        XCTAssertEqual(host.driver.state, .thinking)
        link.onConversation?(.failed(turn: failed))
        XCTAssertEqual(host.driver.state, .idle, "failure")

        let done = try await send(model, link)
        XCTAssertEqual(host.driver.state, .thinking)
        link.onConversation?(.turnDone(turn: done))
        XCTAssertEqual(host.driver.state, .idle, "ended without a reply")

        _ = try await send(model, link)
        XCTAssertEqual(host.driver.state, .thinking)
        connection.stop()
        XCTAssertNil(host.hubConversation.turn)
        XCTAssertEqual(host.driver.state, .idle, "disconnect")
    }

    func testTurnTheRouterStartsDoesNotThink() throws {
        let (model, connection, link) = try pairedShell()
        defer { connection.stop() }
        let host = model.faceHost
        link.onConversation?(.mood(turn: "proactive", name: "happy", intensity: 500, durationMS: 1000))
        XCTAssertEqual(host.hubConversation.turn, "proactive")
        host.updateFromShell()
        XCTAssertEqual(host.driver.state, .idle)
    }
}
