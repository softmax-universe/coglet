import AppKit
import SwiftUI
import XCTest
@testable import SoftmaxCore
@testable import Softmax

@MainActor
private final class ConversationTestStore: HubStore {
    func loadKey() throws -> Data? { Data(repeating: 1, count: 32) }
    func saveKey(_ value: Data) throws { XCTFail("Unexpected identity write") }
    func deleteKey() throws { XCTFail("Unexpected identity deletion") }
    func loadHub() throws -> HubPairing? { nil }
    func saveHub(_ value: HubPairing?) throws { XCTFail("Managed pairing must not be persisted") }
}

@MainActor
private final class ConversationTestLink: ConversationHubLink {
    let conversationSupported = true
    var onConversation: ((HubConversationEvent) -> Void)?
    private var event: ((HubLinkEvent) -> Void)?
    private(set) var turns = 0
    func start(key: Data, event: @escaping (HubLinkEvent) -> Void) throws {
        self.event = event
        event(.ready(device: String(repeating: "b", count: 64)))
    }
    func connect(_ pairing: HubPairing) throws { event?(.connected) }
    func stop() { event = nil }
    func conversationTurn(text: String, turnID: String, source: ConversationSource) throws { turns += 1 }
    func conversationCancel(turnID: String) throws {}
}

final class ConversationTests: XCTestCase {
    @MainActor
    func testBundledHubBootstrapAcceptsFirstLaunchAndEnrolledRestart() throws {
        let device = String(repeating: "b", count: 64)
        let hub = String(repeating: "a", count: 64)
        let invite = String(repeating: "c", count: 64)
        for invites in [[device: invite], [:]] {
            let data = try JSONSerialization.data(withJSONObject: [
                "hub": hub, "direct_addresses": ["127.0.0.1:4242"], "invites": invites
            ])
            let pairing = try CogentHubSupervisor.bootstrap(data, device: device)
            XCTAssertEqual(pairing.name, "This Mac")
            XCTAssertEqual(pairing.hub, hub)
            XCTAssertEqual(pairing.addresses, ["127.0.0.1:4242"])
            XCTAssertEqual(pairing.device, device)
            XCTAssertEqual(pairing.invite, invites[device])
        }
    }

    @MainActor
    func testBundledHubBootstrapRejectsMalformedInvitation() throws {
        let device = String(repeating: "b", count: 64)
        for invite in ["", "not-hex", String(repeating: "g", count: 64), String(repeating: "c", count: 63)] {
            let data = try JSONSerialization.data(withJSONObject: [
                "hub": String(repeating: "a", count: 64),
                "direct_addresses": ["127.0.0.1:4242"], "invites": [device: invite]
            ])
            XCTAssertThrowsError(try CogentHubSupervisor.bootstrap(data, device: device)) { error in
                guard case HubError.unavailable = error else {
                    return XCTFail("Expected HubError.unavailable, got \(error)")
                }
            }
        }
    }

    @MainActor
    func testDraftReturnUsesNativeCommandAndUpdatesBinding() {
        var text = "Hello Cogent"
        var focused = false
        var sends = 0
        let view = ConversationDraftEditor(text: Binding(get: { text }, set: { text = $0 }),
            focused: Binding(get: { focused }, set: { focused = $0 }), submit: { sends += 1 })
        let coordinator = view.makeCoordinator()
        let editor = NSTextView()
        XCTAssertTrue(coordinator.textView(editor, doCommandBy: #selector(NSResponder.insertNewline(_:))))
        XCTAssertEqual(sends, 1)
        XCTAssertFalse(coordinator.textView(editor, doCommandBy: #selector(NSResponder.insertLineBreak(_:))))
        editor.string = "Changed"
        coordinator.textDidChange(Notification(name: NSText.didChangeNotification, object: editor))
        XCTAssertEqual(text, "Changed")
    }

    @MainActor
    func testLocalTranscriptionFailureDoesNotBlameConnectedManagedRouter() async throws {
        let link = ConversationTestLink()
        let connection = HubConnection(account: HubAccount(store: ConversationTestStore()), link: link)
        let pairing = try HubPairing.parse("""
            {"name":"Local router","hub":"\(String(repeating: "a", count: 64))","addresses":[]}
            """)
        connection.setLocalManagedPairing(pairing)
        connection.start()
        let model = ShellModel(testing: true, testingHubConnection: connection)
        defer { connection.stop() }
        XCTAssertTrue(connection.isLocalManaged)
        XCTAssertEqual(connection.conversationDestination, .remote)
        XCTAssertTrue(model.routerConnected)
        let status = model.hubStatus

        model.preferredVoiceRoute = .localMac
        enum RecognitionFailure: Error { case noSpeech }
        var recognitionAttempts = 0
        let voice = AppRealtimeVoice(shell: model, transcribe: { _ in
            recognitionAttempts += 1
            throw RecognitionFailure.noSpeech
        })
        defer { voice.close() }
        voice.session.manager.localSpeechAvailable = true
        model.ptt.setState(.thinking)
        let operation = model.ptt.operationID
        let utterance = Utterance(operationID: operation, frames: [], startedAt: 0, endedAt: 1)
        XCTAssertEqual(voice.session.route, .localMac)
        voice.session.onFallback?(utterance)
        // Wait for the operation's completion, not an arbitrary recognition delay.
        for _ in 0..<100 where model.ptt.state == .thinking {
            try await Task.sleep(for: .milliseconds(10))
        }
        XCTAssertEqual(recognitionAttempts, 1)
        XCTAssertEqual(model.ptt.state, .idle)
        XCTAssertEqual(model.activeVoiceRoute, .text)
        XCTAssertEqual(model.voiceRouteReason, "local_speech_unavailable")
        XCTAssertEqual(model.voiceTurn.failure, "Speech unavailable. Use typed input; no audio was uploaded by the local fallback.")
        XCTAssertEqual(link.turns, 0)
        XCTAssertTrue(model.routerConnected)
        XCTAssertEqual(model.hubStatus, status)
        XCTAssertNil(connection.errorMessage)
    }

    @MainActor
    func testRouterInjuredHealsWhenManagedHubConnectsAndComputerDomainRegisters() throws {
        let link = ConversationTestLink()
        let connection = HubConnection(account: HubAccount(store: ConversationTestStore()), link: link)
        let pairing = try HubPairing.parse("""
            {"name":"Local router","hub":"\(String(repeating: "a", count: 64))","addresses":[]}
            """)
        connection.setLocalManagedPairing(pairing)
        let model = ShellModel(testing: true, testingHubConnection: connection)
        defer { connection.stop() }
        model.faceHost.updateFromShell()
        XCTAssertFalse(model.hasWorkingRouter)
        XCTAssertTrue(model.faceHost.routerInjured)
        XCTAssertFalse(model.canSendText)
        connection.start()
        model.faceHost.updateFromShell()
        XCTAssertTrue(model.hasWorkingRouter)
        XCTAssertFalse(model.faceHost.routerInjured)
        model.setComputerDomainConnected(true)
        XCTAssertFalse(model.faceHost.routerInjured)
        model.setComputerDomainConnected(false)
        // Isolated testing shells never gate on the Computer-domain bridge.
        XCTAssertFalse(model.faceHost.routerInjured)
    }

    @MainActor
    func testOfflineTextRefusesWithoutShowingTurn() async {
        let model = ShellModel(testing: true)
        XCTAssertFalse(model.routerConnected)
        XCTAssertFalse(model.canSendText)
        let blank = await model.submitText(" \n ")
        let offline = await model.submitText("Keep my draft")
        XCTAssertFalse(blank)
        XCTAssertFalse(offline)
        XCTAssertTrue(model.conversationTurns.isEmpty)
        XCTAssertFalse(model.sendingText)
    }
}
