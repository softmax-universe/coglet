import AppKit
import SwiftUI
import XCTest
import Darwin
@testable import SoftmaxCore
@testable import Softmax

@MainActor
private final class HeldMediaDuration {
    var started = false
    var finished = false
    var cancelled = false
    private var continuation: CheckedContinuation<Double?, Never>?
    func wait() async -> Double? {
        started = true
        let result = await withCheckedContinuation { continuation = $0 }
        cancelled = Task.isCancelled
        return result
    }
    func release() { continuation?.resume(returning: 4); continuation = nil }
}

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
    let conversationSupported: Bool
    var domainUpdatesSupported: Bool
    init(conversationSupported: Bool = true, domainUpdatesSupported: Bool = false) {
        self.conversationSupported = conversationSupported
        self.domainUpdatesSupported = domainUpdatesSupported
    }
    var onConversation: ((HubConversationEvent) -> Void)?
    private var event: ((HubLinkEvent) -> Void)?
    private(set) var turns = 0
    private(set) var texts: [String] = []
    private(set) var cancelledTurns: [String] = []
    private(set) var replyAudio: [Bool] = []
    private(set) var consumedUpdates: [(domain: String, turnID: String)] = []
    var conversationImagesSupported = true
    var images: [ConversationImage] = []
    func conversationImageTurn(text: String, turnID: String, image: ConversationImage) throws {
        if failTurns { throw HubError.unavailable }
        texts.append(text); images.append(image)
    }
    var failTurns = false
    var failConsumes = false
    func start(key: Data, event: @escaping (HubLinkEvent) -> Void) throws {
        self.event = event
        event(.ready(device: String(repeating: "b", count: 64)))
    }
    func connect(_ pairing: HubPairing) throws { event?(.connected) }
    func stop() { event = nil }
    func conversationTurn(text: String, turnID: String, source: ConversationSource) throws {
        if failTurns { throw HubError.unavailable }
        turns += 1; texts.append(text)
    }
    func conversationCancel(turnID: String) throws {
        cancelledTurns.append(turnID)
    }
    func replyModeChanged(audio: Bool) throws { replyAudio.append(audio) }
    func consumeDomainUpdates(domain: String, turnID: String) throws {
        if failConsumes { throw HubError.unavailable }
        consumedUpdates.append((domain, turnID))
    }
    private(set) var dismissedUpdates: [String] = []
    var failDismissals = false
    func dismissDomainUpdates(domain: String, ids: [String]) throws {
        if failDismissals { throw HubError.unavailable }
        dismissedUpdates += ids
    }
}

@MainActor
private final class RecordingLauncher: AppLaunching {
    private(set) var launched: [String] = []
    func installedApps() -> [InstalledApp] {
        [InstalledApp(name: "Minecraft", bundleID: "com.mojang.minecraftlauncher", path: "/Applications/Minecraft.app")]
    }
    func isRunning(bundleID: String) -> Bool { false }
    func activate(bundleID: String) -> Bool { false }
    func launch(_ app: InstalledApp) async -> Bool { launched.append(app.bundleID); return true }
}

final class ConversationTests: XCTestCase {
    @MainActor
    func testImageOnlySendAndRefusalsKeepBytesOutOfHistory() async throws {
        let link = ConversationTestLink()
        let connection = HubConnection(account: HubAccount(store: ConversationTestStore()), link: link)
        connection.setLocalManagedPairing(try HubPairing.parse("""
            {"name":"Local router","hub":"\(String(repeating: "a", count: 64))","addresses":[]}
            """))
        connection.start(); defer { connection.stop() }
        let model = ShellModel(testing: true, testingHubConnection: connection)
        let image = try ConversationImage(type: "image/png", bytes: Data([137,80,78,71,13,10,26,10]))
        let sent = await model.submitText("", image: image)
        XCTAssertTrue(sent); XCTAssertEqual(link.images, [image])
        XCTAssertEqual(link.texts, ["What is in this picture?"])
        XCTAssertEqual(model.conversationTurns, ["(I showed you a picture.) What is in this picture?"])
        link.conversationImagesSupported = false
        let oldRouter = await model.submitText("look", image: image)
        XCTAssertFalse(oldRouter); XCTAssertNotNil(model.textSendError)
        link.conversationImagesSupported = true; link.failTurns = true
        let failed = await model.submitText("look", image: image)
        XCTAssertFalse(failed); XCTAssertEqual(link.images.count, 1)
        XCTAssertFalse(model.conversationTurns.joined().contains(image.data))
    }

    func testComputerBridgePluginCatalogUsesCoreAllowlistAndKeepsFirstEntry() {
        let tools: [[String: Any]] = [
            ["name": "unknown.tool"], ["name": 42], [:],
            ["name": AppLauncherCore.launchTool, "description": "first"],
            ["name": AppLauncherCore.launchTool, "description": "duplicate"]
        ] + AgentToolName.all.filter { $0 != AppLauncherCore.launchTool }.map { ["name": $0] }
        let admitted = ComputerDomainBridge.admissiblePluginTools(tools)
        XCTAssertEqual(admitted.compactMap { $0["name"] as? String },
                       [AppLauncherCore.launchTool] + AgentToolName.all.filter { $0 != AppLauncherCore.launchTool })
        XCTAssertEqual(admitted.first?["description"] as? String, "first")
        XCTAssertTrue(ComputerDomainBridge.admissiblePluginTools([]).isEmpty)
    }

    @MainActor
    func testVoiceCommandSkipsHubDeliveryAndMissIsUnchanged() async throws {
        let link = ConversationTestLink()
        let connection = HubConnection(account: HubAccount(store: ConversationTestStore()), link: link)
        connection.setLocalManagedPairing(try HubPairing.parse("""
            {"name":"Local router","hub":"\(String(repeating: "a", count: 64))","addresses":[]}
            """))
        connection.start()
        let model = ShellModel(testing: true, testingHubConnection: connection)
        defer { connection.stop() }
        let launcher = RecordingLauncher()
        model.appLauncher = launcher
        XCTAssertEqual(connection.conversationDestination, .remote)

        try await model.deliverConversation("run Minecraft", source: .voice, generation: model.runtime.generation)
        XCTAssertEqual(launcher.launched, ["com.mojang.minecraftlauncher"])
        XCTAssertEqual(link.turns, 0, "a handled command never reaches the hub")
        XCTAssertEqual(model.localReply, "Opening Minecraft")
        XCTAssertEqual(model.conversationTurns, ["run Minecraft", "Opening Minecraft"])

        // Typed source records in the same order as voice: user text first, then the reply.
        model.conversationTurns.removeAll()
        try await model.deliverConversation("open Minecraft", source: .text, generation: model.runtime.generation)
        XCTAssertEqual(model.conversationTurns, ["open Minecraft", "Opening Minecraft"])
        XCTAssertTrue(model.localTurnRecorded, "submitText must not append the user text a second time")
        XCTAssertEqual(link.turns, 0)
        model.localTurnRecorded = false

        try await model.deliverConversation("how do I run Minecraft on Linux", source: .voice, generation: model.runtime.generation)
        XCTAssertEqual(link.turns, 1, "a miss is delivered to the hub unchanged")
        XCTAssertEqual(launcher.launched.count, 2)

        model.plugins.setEnabled(false, id: AppLauncherCore.pluginID)
        defer { model.plugins.setEnabled(true, id: AppLauncherCore.pluginID) }
        try await model.deliverConversation("run Minecraft", source: .text, generation: model.runtime.generation)
        XCTAssertEqual(link.turns, 2, "a disabled plugin falls through to the hub")
        XCTAssertEqual(launcher.launched.count, 2)
    }

    @MainActor
    func testLocalScrollTypedAndVoiceConsumeErrorsWithoutModelOrDuplicateUser() async throws {
        let link = ConversationTestLink()
        let connection = HubConnection(account: HubAccount(store: ConversationTestStore()), link: link)
        connection.setLocalManagedPairing(try HubPairing.parse("""
            {"name":"Local router","hub":"\(String(repeating: "a", count: 64))","addresses":[]}
            """))
        connection.start()
        defer { connection.stop() }
        let model = ShellModel(testing: true, testingHubConnection: connection)
        model.localScrollContext = { _, seq in seq == 42 }
        model.foregroundObserver.installTestSnapshot(.init(seq: 42, appBundleID: "com.google.Chrome", appName: "Browser", executableName: "Browser"))
        model.pttFocusSeq = 42
        // The adapter is deliberately disconnected. Admission is still terminal.
        guard case .handled = model.routeLocalScroll("scroll down", source: .text) else { return XCTFail("not admitted") }
        let typed = try XCTUnwrap(model.localBrowserScroll)
        XCTAssertEqual(model.faceHost.hubConversation.turn, typed.turn)
        // A rejected proactive update must retire helper ownership, not only hide playback.
        model.receiveHubTurnEvent(.caption(turn: "proactive", text: "Hello", chunk: 0))
        XCTAssertTrue(link.cancelledTurns.contains("proactive"))
        model.receiveHubTurnEvent(.turnDone(turn: typed.turn))
        XCTAssertEqual(model.faceHost.hubConversation.turn, typed.turn)
        await typed.task?.value
        XCTAssertEqual(link.turns, 0)
        XCTAssertEqual(model.conversationTurns, ["scroll down"])
        guard case .handled = model.routeLocalScroll("scroll up", source: .voice) else { return XCTFail("not admitted") }
        let voice = try XCTUnwrap(model.localBrowserScroll)
        await voice.task?.value
        XCTAssertEqual(link.turns, 0)
        XCTAssertEqual(model.conversationTurns, ["scroll down", "scroll up"])
        let submitted = await model.submitText("scroll down")
        XCTAssertTrue(submitted)
        XCTAssertEqual(model.conversationTurns.filter { $0 == "scroll down" }.count, 2)
        XCTAssertEqual(link.turns, 0)
        try await model.deliverConversation("scroll up", source: .voice, generation: model.runtime.generation)
        XCTAssertEqual(link.turns, 0)
        // Fresh later router turns still work, and stale terminal/audio/caption events don't own them.
        try await model.deliverConversation("explain scrolling", source: .text, generation: model.runtime.generation)
        let router = model.faceHost.hubConversation.turn
        for event in [HubConversationEvent.caption(turn: typed.turn, text: "stale", chunk: 0),
                      .audio(turn: voice.turn, chunk: 0, seq: 0, frames: [], finalAudio: true, final: true),
                      .failed(turn: typed.turn), .turnDone(turn: voice.turn)] {
            model.receiveHubTurnEvent(event)
        }
        XCTAssertEqual(model.faceHost.hubConversation.turn, router)
        XCTAssertEqual(link.turns, 1)
    }

    @MainActor
    func testPlainPageCommandsNeverReachRouterButQualifiedRequestsDo() async throws {
        let link = ConversationTestLink()
        let connection = HubConnection(account: HubAccount(store: ConversationTestStore()), link: link)
        connection.setLocalManagedPairing(try HubPairing.parse("""
            {"name":"Local router","hub":"\(String(repeating: "a", count: 64))","addresses":[]}
            """))
        connection.start()
        defer { connection.stop() }
        let model = ShellModel(testing: true, testingHubConnection: connection)
        model.localScrollContext = { _, _ in true }
        model.foregroundObserver.installTestSnapshot(.init(seq: 42, appBundleID: "com.google.Chrome", appName: "Browser", executableName: "Browser"))
        model.pttFocusSeq = 42
        for text in ["dark mode", "turn off dark mode", "undo the last change", "larger text", "smaller text"] {
            for source in [ConversationSource.text, .voice] {
                try await model.deliverConversation(text, source: source, generation: model.runtime.generation)
                await model.localBrowserScroll?.task?.value
                XCTAssertEqual(link.turns, 0, "even a disconnected adapter must not fall back to a model")
            }
        }
        for text in ["make only the sidebar dark", "dark mode always", "dark mode and send it", "remove ads"] {
            try await model.deliverConversation(text, source: .text, generation: model.runtime.generation)
        }
        XCTAssertEqual(link.turns, 4)
    }

    @MainActor
    func testNamedActionGoesToRouterOnceOnlyIfNotStopped() async throws {
        let link = ConversationTestLink()
        let connection = HubConnection(account: HubAccount(store: ConversationTestStore()), link: link)
        connection.setLocalManagedPairing(try HubPairing.parse("""
            {"name":"Local router","hub":"\(String(repeating: "a", count: 64))","addresses":[]}
            """))
        connection.start()
        defer { connection.stop() }
        let model = ShellModel(testing: true, testingHubConnection: connection)
        model.localScrollContext = { _, _ in true }
        model.foregroundObserver.installTestSnapshot(.init(seq: 42, appBundleID: "com.google.Chrome", appName: "Browser", executableName: "Browser"))
        // The adapter is disconnected, so no input can have been sent.
        let submitted = await model.submitText("click Details")
        XCTAssertTrue(submitted)
        XCTAssertEqual(link.turns, 1)
        XCTAssertEqual(model.conversationTurns, ["click Details"])
        XCTAssertNil(model.localBrowserScroll)

        guard case .handled = model.routeLocalScroll("tick News", source: .text) else { return XCTFail("not admitted") }
        let stopped = try XCTUnwrap(model.localBrowserScroll)
        model.cancelHubConversation()
        let handsOver = await model.finishLocalAction(stopped)
        XCTAssertFalse(handsOver)
        XCTAssertEqual(link.turns, 1)
    }

    @MainActor
    func testLocalScrollReplacementRetiresBeforeOldCallback() async throws {
        let link = ConversationTestLink()
        let connection = HubConnection(account: HubAccount(store: ConversationTestStore()), link: link)
        connection.setLocalManagedPairing(try HubPairing.parse("""
            {"name":"Local router","hub":"\(String(repeating: "a", count: 64))","addresses":[]}
            """))
        connection.start()
        defer { connection.stop() }
        let model = ShellModel(testing: true, testingHubConnection: connection)
        model.localScrollContext = { _, _ in true }
        model.pttFocusSeq = 1
        guard case .handled = model.routeLocalScroll("scroll up", source: .voice) else { return XCTFail("not admitted") }
        let old = try XCTUnwrap(model.localBrowserScroll)
        guard case .handled = model.routeLocalScroll("scroll down", source: .voice) else { return XCTFail("not admitted") }
        let next = try XCTUnwrap(model.localBrowserScroll)
        XCTAssertFalse(old === next)
        XCTAssertEqual(model.faceHost.hubConversation.turn, next.turn)
        model.cancelHubConversation()
        await old.task?.value
        XCTAssertNil(model.localBrowserScroll)
        await next.task?.value
        XCTAssertNil(model.faceHost.hubConversation.turn)
        model.localScrollContext = { _, _ in false }
        try await model.deliverConversation("scroll up", source: .voice, generation: model.runtime.generation)
        XCTAssertEqual(link.turns, 1, "unknown, nonbrowser or stale context falls through before begin")
    }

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
        try await assertLocalFailure(NSError(domain: "recognition", code: 1), notice: VoiceNotices.speech)
    }

    @MainActor
    func testDeniedSpeechNamesPermissionInsteadOfAskingToRetry() async throws {
        try await assertLocalFailure(LocalSpeechInput.Failure.permissionDenied, notice: VoiceNotices.speechPermission)
    }

    @MainActor
    private func assertLocalFailure(_ error: any Error, notice: String) async throws {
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
        var recognitionAttempts = 0
        let voice = AppRealtimeVoice(shell: model, transcribe: { _ in
            recognitionAttempts += 1
            throw error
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
        XCTAssertEqual([model.voiceTurn.failure, model.replies.presenter.visibleText], [notice, notice])
        XCTAssertEqual(link.turns, 0)
        XCTAssertTrue(model.routerConnected)
        XCTAssertEqual(model.hubStatus, status)
        XCTAssertNil(connection.errorMessage)
    }

    @MainActor
    func testRealtimeTranscriptSilenceFinishesWithoutDegradingRoute() async throws {
        let model = ShellModel(testing: true)
        var deliveries = 0
        let voice = AppRealtimeVoice(shell: model, deliver: { _ in deliveries += 1 })
        defer { voice.close() }
        model.ptt.setState(.thinking)
        voice.session.onTranscript?(" \n\t ", model.ptt.operationID)
        for _ in 0..<100 where model.ptt.state == .thinking {
            try await Task.sleep(for: .milliseconds(10))
        }
        XCTAssertEqual(model.ptt.state, .idle)
        XCTAssertNil(model.voiceRouteReason)
        XCTAssertNil(model.voiceTurn.failure)
        XCTAssertEqual(deliveries, 0); XCTAssertEqual(model.replies.presenter.visibleText, VoiceNotices.silence)
    }

    @MainActor
    func testRealtimeTranscriptCancelledBeforeTaskStartsDoesNotDeliver() async throws {
        let model = ShellModel(testing: true)
        var deliveries = 0
        let voice = AppRealtimeVoice(shell: model, deliver: { _ in deliveries += 1 })
        defer { voice.close() }
        model.ptt.setState(.thinking)
        voice.session.onTranscript?("cancel before delivery", model.ptt.operationID)
        // MainActor has not yielded: interrupt cancels the queued task without
        // changing the PTT operation or state.
        voice.interrupt()
        try await Task.sleep(for: .milliseconds(100))
        XCTAssertEqual(deliveries, 0)
        XCTAssertEqual(model.ptt.state, .thinking)
        XCTAssertNil(model.voiceTurn.failure)
    }

    @MainActor
    func testRealtimeTranscriptLateDeliveryCannotMutateCancelledOrReplacementTurn() async throws {
        // A continuation deliberately ignores cancellation, like an in-flight
        // runtime handoff. Exercise both the success and error completion paths.
        for fails in [false, true] {
            for replacement in ["cancel", "new_operation", "new_transcript"] {
                let model = ShellModel(testing: true)
                var pending: CheckedContinuation<Void, Error>?
                var completed = false
                var cancelled = false
                var deliveries = 0
                let voice = AppRealtimeVoice(shell: model, deliver: { _ in
                    deliveries += 1
                    if deliveries > 1 { return }
                    defer { completed = true; cancelled = Task.isCancelled }
                    try await withCheckedThrowingContinuation { pending = $0 }
                })
                defer { voice.close() }
                model.ptt.setState(.thinking)
                let operation = model.ptt.operationID
                voice.session.onTranscript?("first turn", operation)
                for _ in 0..<100 where pending == nil {
                    try await Task.sleep(for: .milliseconds(10))
                }
                let continuation = try XCTUnwrap(pending)
                if replacement == "cancel" {
                    model.ptt.cancel()
                } else {
                    // setState advances the operation without invoking onCancel:
                    // operation fencing must work even if the old task survives.
                    model.ptt.setState(.thinking)
                    if replacement == "new_transcript" {
                        voice.session.onTranscript?("second turn", model.ptt.operationID)
                        for _ in 0..<100 where deliveries < 2 {
                            try await Task.sleep(for: .milliseconds(10))
                        }
                        XCTAssertEqual(deliveries, 2)
                    }
                }
                model.voiceRouteReason = "new_turn_route"
                model.recordVoiceTurnFailed("new turn failure")
                let state = model.ptt.state
                let currentOperation = model.ptt.operationID
                if fails { continuation.resume(throwing: HubError.unavailable) }
                else { continuation.resume() }
                for _ in 0..<100 where !completed {
                    try await Task.sleep(for: .milliseconds(10))
                }
                XCTAssertTrue(completed)
                if replacement != "new_operation" { XCTAssertTrue(cancelled, replacement) }
                XCTAssertEqual(model.voiceRouteReason, "new_turn_route", replacement)
                XCTAssertEqual(model.voiceTurn.failure, "new turn failure", replacement)
                XCTAssertEqual(model.ptt.state, state, replacement)
                XCTAssertEqual(model.ptt.operationID, currentOperation, replacement)
            }
        }
    }

    @MainActor
    func testRealtimeTranscriptDeliveryStartingPlaybackStillCompletesOwnTurn() async throws {
        // Delivery may begin playback, which advances the PTT operation once
        // (setState(.speaking)). That is the turn's own reply, not a replacement.
        for fails in [false, true] {
            let model = ShellModel(testing: true)
            var delivered = false
            let voice = AppRealtimeVoice(shell: model, deliver: { _ in
                model.ptt.setState(.speaking)
                delivered = true
                if fails { throw HubError.unavailable }
            })
            defer { voice.close() }
            model.ptt.setState(.thinking)
            voice.session.onTranscript?("hello", model.ptt.operationID)
            for _ in 0..<100 where !delivered {
                try await Task.sleep(for: .milliseconds(10))
            }
            try await Task.sleep(for: .milliseconds(50))
            XCTAssertTrue(delivered)
            if fails {
                XCTAssertNotNil(model.voiceTurn.failure)
            } else {
                XCTAssertNil(model.voiceTurn.failure)
            }
            // Playback owns the speaking state; the late completion must not clobber it.
            XCTAssertEqual(model.ptt.state, .speaking)
        }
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
        model.setComputerBridgeRegistered(true)
        XCTAssertFalse(model.faceHost.routerInjured)
        model.setComputerBridgeRegistered(false)
        // Isolated testing shells never gate on the Computer-domain bridge.
        XCTAssertFalse(model.faceHost.routerInjured)
    }

    @MainActor
    func testConfiguredComputerBridgeGatesManagedRouterHealth() throws {
        let connection = HubConnection(account: HubAccount(store: ConversationTestStore()), link: ConversationTestLink())
        connection.setLocalManagedPairing(try HubPairing.parse("""
            {"name":"Local router","hub":"\(String(repeating: "a", count: 64))","addresses":[]}
            """))
        connection.start()
        let model = ShellModel(testing: true, testingHubConnection: connection)
        let bridge = ComputerDomainBridge { _ in .init(value: [:]) }
        model.computerBridge = bridge
        defer { bridge.stop(); connection.stop() }
        XCTAssertNil(model.faceHost.presenceBadge)
        XCTAssertFalse(model.computerBridgeRegistered)
        XCTAssertFalse(model.hasWorkingRouter)
        XCTAssertTrue(model.faceHost.routerInjured)
        bridge.onRegistrationChanged?(true)
        XCTAssertTrue(model.computerBridgeRegistered)
        XCTAssertTrue(model.hasWorkingRouter)
        XCTAssertFalse(model.faceHost.routerInjured)
        bridge.stop()
        XCTAssertFalse(model.hasWorkingRouter)
        XCTAssertTrue(model.faceHost.routerInjured)
        model.faceHost.presenceBadge = .init(symbol: "desktopcomputer", label: "Computer")
        model.faceHost.updateFromShell()
        XCTAssertTrue(model.hasWorkingRouter, "An active companion keeps the existing health exception")
        XCTAssertFalse(model.faceHost.routerInjured)
    }

    @MainActor
    func testLocalRuntimeDestinationDoesNotRequireComputerRegistration() throws {
        let connection = HubConnection(account: HubAccount(store: ConversationTestStore()),
                                       link: ConversationTestLink(conversationSupported: false))
        connection.setLocalManagedPairing(try HubPairing.parse("""
            {"name":"Local router","hub":"\(String(repeating: "a", count: 64))","addresses":[]}
            """))
        connection.start()
        let model = ShellModel(testing: true, testingHubConnection: connection)
        let bridge = ComputerDomainBridge { _ in .init(value: [:]) }
        model.computerBridge = bridge
        defer { bridge.stop(); connection.stop() }
        XCTAssertEqual(connection.conversationDestination, .local)
        XCTAssertFalse(model.computerBridgeRegistered)
        XCTAssertTrue(model.hasWorkingRouter)
        XCTAssertFalse(model.faceHost.routerInjured)
        XCTAssertEqual(model.canSendText, model.runtime.canSubmitTranscript)
    }

    @MainActor
    func testComputerBridgeSameTargetKeepsRegisteredSocketAndStopDisconnects() async throws {
        let server = try ComputerTestSocket()
        defer { server.close() }
        let bridge = ComputerDomainBridge { _ in .init(value: [:]) }
        var states: [Bool] = []
        bridge.onRegistrationChanged = { states.append($0) }
        defer { bridge.stop() }
        bridge.start(root: server.root, device: "first")
        // Starting again even before registration must preserve the worker.
        bridge.start(root: server.root.appendingPathComponent("."), device: "first")
        let peer = try await server.acceptRegistration(device: "first")
        defer { Darwin.close(peer) }
        try await waitForRegistration { states.last == true }
        let registeredStates = states
        bridge.start(root: server.root, device: "first")
        try await Task.sleep(for: .milliseconds(350))
        XCTAssertEqual(states, registeredStates, "same target must not emit a disconnect")
        var pollPeer = pollfd(fd: peer, events: Int16(POLLIN), revents: 0)
        XCTAssertEqual(Darwin.poll(&pollPeer, 1, 0), 0, "the original socket remains open")
        var listener = pollfd(fd: server.listener, events: Int16(POLLIN), revents: 0)
        XCTAssertEqual(Darwin.poll(&listener, 1, 0), 0, "no second registration connection")
        bridge.stop()
        XCTAssertEqual(states.last, false)
        XCTAssertEqual(Darwin.poll(&pollPeer, 1, 1000), 1)
    }

    @MainActor
    func testComputerBridgeReconnectAndTargetReplacementDoNotPublishStaleDisconnect() async throws {
        let server = try ComputerTestSocket()
        defer { server.close() }
        let bridge = ComputerDomainBridge { _ in .init(value: [:]) }
        var states: [Bool] = []
        bridge.onRegistrationChanged = { states.append($0) }
        defer { bridge.stop() }
        bridge.start(root: server.root, device: "first")
        let first = try await server.acceptRegistration(device: "first")
        try await waitForRegistration { states.last == true }
        Darwin.close(first)
        try await waitForRegistration { states.last == false }
        let second = try await server.acceptRegistration(device: "first")
        defer { Darwin.close(second) }
        try await waitForRegistration { states.last == true }
        bridge.start(root: server.root, device: "replacement")
        let replacement = try await server.acceptRegistration(device: "replacement")
        defer { Darwin.close(replacement) }
        try await waitForRegistration { states.last == true }
        let count = states.count
        try await Task.sleep(for: .milliseconds(350))
        XCTAssertEqual(states.count, count, "old workers cannot overwrite the replacement registration")
    }

    @MainActor
    func testComputerBridgeRetriesWhenRegistrationAcknowledgementIsWithheld() async throws {
        let server = try ComputerTestSocket()
        defer { server.close() }
        let bridge = ComputerDomainBridge(registrationTimeout: 0.1) { _ in .init(value: [:]) }
        var registered = false
        bridge.onRegistrationChanged = { registered = $0 }
        defer { bridge.stop() }
        bridge.start(root: server.root, device: "first")
        let stalled = try await server.acceptRegistration(device: "first", acknowledge: false)
        defer { Darwin.close(stalled) }
        XCTAssertFalse(registered)
        let recovered = try await server.acceptRegistration(device: "first")
        defer { Darwin.close(recovered) }
        try await waitForRegistration { registered }
    }

    @MainActor
    func testComputerBridgeAnswersScreenContextWhileAnotherCallRuns() async throws {
        let server = try ComputerTestSocket()
        defer { server.close() }
        let tools = SlowTools()
        let bridge = ComputerDomainBridge { await tools.perform($0) }
        defer { bridge.stop(); tools.release() }
        bridge.start(root: server.root, device: "first")
        let peer = try await server.acceptRegistration(device: "first")
        defer { Darwin.close(peer) }
        try send("a", "slow", to: peer)
        try await waitForRegistration { tools.started == ["slow"] }
        try send("b", "next", to: peer)
        try send("c", "context.now", to: peer)
        let early = try await resultID(from: peer)
        XCTAssertEqual(early, callID("c"), "context.now does not wait")
        XCTAssertEqual(tools.started, ["slow", "context.now"], "other calls wait their turn")
        tools.release()
        let first = try await resultID(from: peer)
        let second = try await resultID(from: peer)
        XCTAssertEqual([first, second], [callID("a"), callID("b")])
        XCTAssertEqual(tools.started, ["slow", "context.now", "next"])
    }

    @MainActor
    func testComputerBridgeStopWritesNothingLateAndDropsWaitingCalls() async throws {
        let server = try ComputerTestSocket()
        defer { server.close() }
        let tools = SlowTools()
        let bridge = ComputerDomainBridge { await tools.perform($0) }
        defer { bridge.stop(); tools.release() }
        bridge.start(root: server.root, device: "first")
        let peer = try await server.acceptRegistration(device: "first")
        defer { Darwin.close(peer) }
        try send("a", "slow", to: peer)
        try await waitForRegistration { tools.started == ["slow"] }
        try send("b", "next", to: peer)
        try send("c", "context.now", to: peer)
        _ = try await resultID(from: peer)
        bridge.stop()
        tools.release()
        try await waitForRegistration { tools.finished.contains("slow") }
        var closed = pollfd(fd: peer, events: Int16(POLLIN), revents: 0)
        XCTAssertEqual(Darwin.poll(&closed, 1, 1000), 1)
        var byte: UInt8 = 0
        XCTAssertEqual(Darwin.read(peer, &byte, 1), 0, "end of stream, with no late result")
        XCTAssertEqual(tools.started, ["slow", "context.now"])
    }

    @MainActor
    func testComputerBridgeReplacementDoesNotReceiveOldResultsOrCalls() async throws {
        let server = try ComputerTestSocket()
        defer { server.close() }
        let tools = SlowTools()
        let bridge = ComputerDomainBridge { await tools.perform($0) }
        defer { bridge.stop(); tools.release() }
        bridge.start(root: server.root, device: "first")
        let lost = try await server.acceptRegistration(device: "first")
        try send("a", "slow", to: lost)
        try await waitForRegistration { tools.started == ["slow"] }
        try send("b", "next", to: lost)
        try send("c", "context.now", to: lost)
        _ = try await resultID(from: lost)
        defer { Darwin.close(lost) }
        bridge.start(root: server.root, device: "replacement")
        let peer = try await server.acceptRegistration(device: "replacement")
        defer { Darwin.close(peer) }
        tools.release()
        try await waitForRegistration { tools.finished.contains("slow") }
        try send("d", "after", to: peer)
        let answered = try await resultID(from: peer)
        XCTAssertEqual(answered, callID("d"))
        XCTAssertEqual(tools.started, ["slow", "context.now", "after"])
    }

    @MainActor
    func testComputerBridgeDiscardsAbandonedMediaWithoutPruning() async throws {
        for reason in ["turn", "deadline", "disconnect"] {
            let server = try ComputerTestSocket()
            defer { server.close() }
            // Darwin's per-user temporary directory has writable non-sticky
            // ancestors. Keep media under private home ancestry, not the socket root.
            let surfaces = FileManager.default.homeDirectoryForCurrentUser
                .appendingPathComponent("bridge-media-" + UUID().uuidString)
            defer { try? FileManager.default.removeItem(at: surfaces) }
            try FileManager.default.createDirectory(at: surfaces, withIntermediateDirectories: true,
                                                    attributes: [.posixPermissions: 0o700])
            let store = MediaStore(surfaces: surfaces)
            let bytes = Data([0, 0, 0, 24] + Array("ftypisom".utf8))
            let retained = try (0..<20).map { _ in
                let url = try store.stage(bytes, suffix: "mp4")
                store.commit(url)
                return url
            }
            let reply = try JSONSerialization.data(withJSONObject: ["steps": [
                ["type": "model_output", "content": [["type": "video", "data": bytes.base64EncodedString()]]]
            ]])
            let held = HeldMediaDuration()
            var turn: String? = "live"
            let media = MediaGenerationCore(key: { "fixture" }, send: { _ in (200, reply) },
                store: store, duration: { _ in await held.wait() })
            let bridge = ComputerDomainBridge(currentTurn: { turn }) { _ in
                let result = (try? await media.generateVideo(["prompt": "a boat"])) ?? ["error": "cancelled"]
                held.finished = true
                return .init(value: result)
            }
            defer { bridge.stop(); held.release() }
            bridge.start(root: server.root, device: "first")
            let peer = try await server.acceptRegistration(device: "first")
            defer { Darwin.close(peer) }
            try ComputerDomainBridge.write(["kind": "tool_call", "id": callID("a"),
                "capability": MediaGenerationCore.videoTool, "arguments": ["prompt": "a boat"],
                "turn_id": "live", "expires_at": Date().addingTimeInterval(reason == "deadline" ? 0.2 : 10).timeIntervalSince1970], fd: peer)
            try await waitForRegistration { held.started }
            if reason == "turn" { turn = nil }
            if reason == "disconnect" { bridge.stop() }
            // The decoder deliberately ignores cancellation, just as a held native load might.
            try await Task.sleep(for: .milliseconds(reason == "deadline" ? 250 : 50))
            held.release()
            try await waitForRegistration { held.finished }
            XCTAssertTrue(held.cancelled, reason)
            if reason != "disconnect" {
                let result = try await Task.detached {
                    ComputerDomainBridge.Payload(value: try ComputerDomainBridge.read(fd: peer,
                        deadline: Date().addingTimeInterval(2)))
                }.value
                XCTAssertEqual((result.value["result"] as? [String: Any])?["error"] as? String, "cancelled")
            }
            XCTAssertEqual(Set(try FileManager.default.contentsOfDirectory(atPath: store.folder.path)),
                           Set(retained.map(\.lastPathComponent)), reason)
            for url in retained { XCTAssertEqual(try Data(contentsOf: url), bytes, reason) }
        }
    }

    private func callID(_ digit: String) -> String { String(repeating: digit, count: 32) }

    @MainActor
    private func send(_ digit: String, _ tool: String, to peer: Int32) throws {
        try ComputerDomainBridge.write(["kind": "tool_call", "id": callID(digit), "capability": tool,
                                        "arguments": [String: Any]()], fd: peer)
    }

    /// Reads off the main actor, which the bridge's handler needs.
    @MainActor
    private func resultID(from peer: Int32) async throws -> String? {
        try await Task.detached {
            try ComputerDomainBridge.read(fd: peer, deadline: Date().addingTimeInterval(2))["id"] as? String
        }.value
    }

    @MainActor
    private func waitForRegistration(_ ready: () -> Bool) async throws {
        for _ in 0..<200 {
            if ready() { return }
            try await Task.sleep(for: .milliseconds(10))
        }
        XCTFail("registration state did not arrive")
    }

    @MainActor
    func testBubblePanelResizesForMultilineDraftAndSendError() async throws {
        let link = ConversationTestLink()
        let connection = HubConnection(account: HubAccount(store: ConversationTestStore()), link: link)
        connection.setLocalManagedPairing(try HubPairing.parse("""
            {"name":"Local router","hub":"\(String(repeating: "a", count: 64))","addresses":[]}
            """))
        connection.start()
        defer { connection.stop() }
        let model = ShellModel(testing: true, testingHubConnection: connection)
        let overlay = OrbOverlay(model: model)
        overlay.conversationAnchor = { CGRect(x: 400, y: 300, width: 68, height: 68) }
        overlay.showChat(voice: false, typing: true, activate: false)
        defer { overlay.dismissChat() }
        let panel = try XCTUnwrap(NSApp.windows.first { $0.identifier?.rawValue == "softmax.chat" && $0.isVisible })
        func settle() async throws {
            for _ in 0..<20 { try await Task.sleep(for: .milliseconds(10)) }
        }
        func editor(in view: NSView) -> NSTextView? {
            if let text = view as? NSTextView { return text }
            return view.subviews.lazy.compactMap { editor(in: $0) }.first
        }
        try await settle()
        let initial = panel.frame.height
        let text = try XCTUnwrap(editor(in: try XCTUnwrap(panel.contentView)))
        text.string = "First line\nSecond line\nThird line"
        text.delegate?.textDidChange?(Notification(name: NSText.didChangeNotification, object: text))
        try await settle()
        XCTAssertGreaterThan(panel.frame.height, initial, "multiline draft grows the native panel")
        let multiline = panel.frame.height
        link.failTurns = true
        let failed = await model.submitText("Test failure")
        XCTAssertFalse(failed)
        XCTAssertNotNil(model.textSendError)
        try await settle()
        XCTAssertGreaterThan(panel.frame.height, multiline, "send errors must not clip the composer")
        link.failTurns = false
        let sent = await model.submitText("Test recovery")
        XCTAssertTrue(sent)
        XCTAssertNil(model.textSendError)
        text.string = ""
        text.delegate?.textDidChange?(Notification(name: NSText.didChangeNotification, object: text))
        try await settle()
        XCTAssertEqual(panel.frame.height, initial, accuracy: 1, "clearing content shrinks the panel")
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

    @MainActor
    func testPendingDomainUpdatesSuppressRouterInjuredWithoutActivePresenceBadge() throws {
        let link = ConversationTestLink(conversationSupported: true, domainUpdatesSupported: true)
        let connection = HubConnection(account: HubAccount(store: ConversationTestStore()), link: link)
        connection.setLocalManagedPairing(try HubPairing.parse("""
            {"name":"Local router","hub":"\(String(repeating: "a", count: 64))","addresses":[]}
            """))
        connection.start()
        let model = ShellModel(testing: true, testingHubConnection: connection)
        let bridge = ComputerDomainBridge { _ in .init(value: [:]) }
        model.computerBridge = bridge
        defer { bridge.stop(); connection.stop() }
        XCTAssertFalse(model.computerBridgeRegistered)
        XCTAssertTrue(model.faceHost.routerInjured)

        let item = HubPendingDomainUpdate(domain: "minecraft", badge: .init(symbol: "M", label: "Minecraft"), count: 2)
        link.onConversation?(.presenceUpdate(revision: 1, activeApp: "computer", badge: nil, pendingUpdates: [item]))
        XCTAssertEqual(model.faceHost.pendingDomainUpdates, [item])
        XCTAssertTrue(model.hasWorkingRouter)
        XCTAssertFalse(model.faceHost.routerInjured, "Babybear must not render injured under a lit companion update bubble")

        link.onConversation?(.presenceUpdate(revision: 2, activeApp: "computer", badge: nil, pendingUpdates: []))
        XCTAssertTrue(model.faceHost.pendingDomainUpdates.isEmpty)
        XCTAssertTrue(model.faceHost.routerInjured)
    }

    @MainActor
    func testStopAfterExtensionEnableContinuationBeforeFirstBrowserOperation() async throws {
        let link = ConversationTestLink()
        let connection = HubConnection(account: HubAccount(store: ConversationTestStore()), link: link)
        connection.setLocalManagedPairing(try HubPairing.parse("""
            {"name":"Local router","hub":"\(String(repeating: "a", count: 64))","addresses":[]}
            """))
        connection.start()
        defer { connection.stop() }
        let model = ShellModel(testing: true, testingHubConnection: connection)

        model.continueAfterExtensionEnable("find a lamp")
        let turn = try XCTUnwrap(model.faceHost.hubConversation.turn)
        XCTAssertEqual(link.turns, 1)
        XCTAssertEqual(link.texts, [ShellModel.restartText("find a lamp")])
        // No browser operation has run: Stop must cancel the pending router turn itself.
        model.browserToolbarClicked(.stop)
        XCTAssertEqual(link.cancelledTurns, [turn])
        XCTAssertNil(model.faceHost.hubConversation.turn)
        XCTAssertEqual(model.browserTurnTools.stoppedRequest, "find a lamp")
        let late = await model.browserTurnTools.perform("browser.open", ["url": "https://example.com"], turn: turn)
        XCTAssertEqual(late["error"] as? String, "cancelled")
        XCTAssertEqual(link.turns, 1, "Stop must not submit another request")
    }

    @MainActor
    func testASecondToolbarClickRestartsTheStoppedChromeRequest() async throws {
        let link = ConversationTestLink()
        let connection = HubConnection(account: HubAccount(store: ConversationTestStore()), link: link)
        connection.setLocalManagedPairing(try HubPairing.parse("""
            {"name":"Local router","hub":"\(String(repeating: "a", count: 64))","addresses":[]}
            """))
        connection.start()
        defer { connection.stop() }
        let model = ShellModel(testing: true, testingHubConnection: connection)
        model.browserToolbarClicked(.restart)
        XCTAssertEqual(link.turns, 0, "nothing was stopped")

        try await model.deliverConversation("find a lamp", source: .text, generation: model.runtime.generation)
        let first = try XCTUnwrap(model.faceHost.hubConversation.turn)
        // No extension is attached here, so mark the turn as a restarted one that is yet to reach Chrome.
        model.browserTurnTools.remember(request: "find a lamp", turn: first, restarted: true)
        model.browserToolbarClicked(.stop)
        XCTAssertEqual(link.cancelledTurns, [first])
        XCTAssertNil(model.faceHost.hubConversation.turn)

        model.browserToolbarClicked(.restart)
        XCTAssertEqual(link.turns, 2)
        XCTAssertNotEqual(model.faceHost.hubConversation.turn, first)
        XCTAssertTrue(try XCTUnwrap(link.texts.last).contains("\"find a lamp\""))
        // A restart that failed, or never got to Chrome, can be tried again.
        link.failTurns = true
        model.browserToolbarClicked(.restart)
        XCTAssertNil(model.faceHost.hubConversation.turn)
        link.failTurns = false
        model.browserToolbarClicked(.restart)
        XCTAssertEqual(link.turns, 3)
        // Stopping the restarted turn keeps the person's own words, not the wrapped ones.
        model.browserToolbarClicked(.stop); model.browserToolbarClicked(.restart)
        XCTAssertEqual(link.texts.last, ShellModel.restartText("find a lamp"))
        let long = String(repeating: "x", count: 4096)
        XCTAssertEqual(ShellModel.restartText(long), long, "the request itself is never dropped")
    }

    @MainActor
    func testConsumeDomainUpdatesBargesInDebouncesAndRestoresBubbleOnFailure() throws {
        let link = ConversationTestLink(conversationSupported: true, domainUpdatesSupported: true)
        let connection = HubConnection(account: HubAccount(store: ConversationTestStore()), link: link)
        connection.setLocalManagedPairing(try HubPairing.parse("""
            {"name":"Local router","hub":"\(String(repeating: "a", count: 64))","addresses":[]}
            """))
        connection.start()
        let model = ShellModel(testing: true, testingHubConnection: connection)
        defer { connection.stop() }

        let mc = HubPendingDomainUpdate(domain: "minecraft", badge: .init(symbol: "M", label: "Minecraft"), count: 3)
        let slack = HubPendingDomainUpdate(domain: "slack", badge: .init(symbol: "S", label: "Slack"), count: 1)
        link.onConversation?(.presenceUpdate(revision: 1, activeApp: "computer", badge: nil, pendingUpdates: [mc, slack]))
        XCTAssertEqual(model.faceHost.pendingDomainUpdates, [mc, slack])

        var stoppedFacePlayback = 0
        model.ptt.setState(.speaking)
        model.stopFacePlayback = { stoppedFacePlayback += 1 }
        let priorTurn = "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa"
        model.faceHost.hubConversation.begin(priorTurn)

        model.consumeDomainUpdates(domain: "minecraft")
        XCTAssertEqual(stoppedFacePlayback, 1)
        XCTAssertEqual(model.ptt.state, .idle)
        XCTAssertEqual(link.cancelledTurns, [priorTurn])
        XCTAssertEqual(link.consumedUpdates.count, 1)
        XCTAssertEqual(link.consumedUpdates.first?.domain, "minecraft")
        XCTAssertEqual(model.faceHost.pendingDomainUpdates, [slack], "clicked domain hides optimistically while in flight")

        model.consumeDomainUpdates(domain: "minecraft")
        XCTAssertEqual(link.consumedUpdates.count, 1)

        let firstTurn = try XCTUnwrap(link.consumedUpdates.first?.turnID)
        link.onConversation?(.failed(turn: firstTurn))
        XCTAssertEqual(model.faceHost.pendingDomainUpdates, [mc, slack], "failed turn before drain must restore M bubble")

        link.failConsumes = true
        model.consumeDomainUpdates(domain: "minecraft")
        XCTAssertEqual(model.faceHost.pendingDomainUpdates, [mc, slack])
        XCTAssertNotNil(model.voiceTurn.failure)

        link.failConsumes = false
        model.consumeDomainUpdates(domain: "minecraft")
        XCTAssertEqual(link.consumedUpdates.count, 2)
        let secondTurn = try XCTUnwrap(link.consumedUpdates.last?.turnID)
        link.onConversation?(.presenceUpdate(revision: 2, activeApp: "computer", badge: nil, pendingUpdates: [slack]))
        link.onConversation?(.turnDone(turn: secondTurn))
        XCTAssertEqual(model.faceHost.pendingDomainUpdates, [slack])
    }

    @MainActor
    func testRepliesAreTextUntilVoiceIsOnAndMutingTurnsVoiceBackIntoText() throws {
        let link = ConversationTestLink()
        let connection = HubConnection(account: HubAccount(store: ConversationTestStore()), link: link)
        connection.setLocalManagedPairing(try HubPairing.parse("""
            {"name":"Local router","hub":"\(String(repeating: "a", count: 64))","addresses":[]}
            """))
        connection.start()
        let model = ShellModel(testing: true, testingHubConnection: connection)
        defer { connection.stop() }
        model.finishOnboarding()
        let presenter = model.replies.presenter
        XCTAssertFalse(model.replies.voice); XCTAssertTrue(model.replies.text)

        model.faceHost.hubConversation.begin("one")
        link.onConversation?(.speech(turn: "one", text: "Written only.", chunk: 0, final: true))
        XCTAssertNil(model.faceHost.hubConversation.turn, "a text reply leaves nothing playing")
        XCTAssertFalse(model.faceHost.speech.active)
        XCTAssertEqual(presenter.visibleText, "Written only.")
        model.ptt.setState(.idle)
        link.onConversation?(.speech(turn: "update", text: "Not now.", chunk: 0, final: true))
        XCTAssertEqual(presenter.visibleText, "Written only.", "an update must not replace an answer being read")
        XCTAssertEqual(link.cancelledTurns, ["update"])

        model.replies.text = false
        XCTAssertNil(presenter.visibleText)
        model.replies.voice = true
        XCTAssertTrue(model.replies.modes.speaks)
        model.replies.outputMuted = true
        XCTAssertEqual(presenter.visibleText, "Written only.", "a muted Mac turns voice replies into text")
        model.replies.outputMuted = false
        XCTAssertEqual(link.replyAudio, [true, false, true])

        model.faceHost.hubConversation.begin("two")
        link.onConversation?(.caption(turn: "two", text: "Out loud.", chunk: 0))
        XCTAssertEqual(model.faceHost.hubConversation.turn, "two")
        XCTAssertNil(presenter.visibleText)
        model.replies.voice = false
        XCTAssertEqual(link.replyAudio, [true, false, true, false])
        link.onConversation?(.audio(turn: "two", chunk: 0, seq: 0, frames: [], finalAudio: true, final: true))
        XCTAssertNil(model.faceHost.hubConversation.turn)
        XCTAssertFalse(model.faceHost.speech.active)
        XCTAssertNil(presenter.visibleText, "both off is silent by choice")
        XCTAssertNil(model.voiceTurn.failure)
    }

    @MainActor
    func testReplyBubblePanelAndClosingTheHaloKeepsTheReply() throws {
        let model = ShellModel(testing: true)
        model.finishOnboarding()
        let presenter = model.replies.presenter
        let overlay = ReplyBubbleOverlay(presenter: presenter, isSpeaking: { false })
        let visible = try XCTUnwrap(NSScreen.main?.visibleFrame)
        let head = CGRect(x: visible.midX, y: visible.minY + 40, width: 120, height: 120)
        defer { overlay.shutdown() }
        overlay.sync(anchor: head)
        XCTAssertNil(overlay.visibleFrame)
        presenter.set("Hello.", chunk: 0, turn: "a")
        overlay.sync(anchor: head)
        XCTAssertGreaterThanOrEqual(try XCTUnwrap(overlay.visibleFrame).minY, head.maxY)
        let panel = try XCTUnwrap(NSApp.windows.first { $0.identifier?.rawValue == "softmax.reply_bubble" && $0.isVisible })
        XCTAssertFalse(panel.canBecomeKey)
        XCTAssertTrue(SoftmaxWindowExclusionRegistry.shared
            .currentExcludedWindowNumbers(includeApplicationWindows: false).contains(panel.windowNumber))
        overlay.sync(anchor: nil)
        XCTAssertNil(overlay.visibleFrame)

        let orb = OrbOverlay(model: model)
        defer { orb.hideChat() }
        orb.showChat(voice: false, activate: false)
        XCTAssertEqual(orb.bubble.presentation, .halo)
        model.faceHost.hubConversation.begin("reply")
        orb.toggleHalo()
        XCTAssertNil(orb.chatFrame)
        XCTAssertEqual(model.faceHost.hubConversation.turn, "reply", "the halo holds the reply toggles")
        orb.showChat(voice: false, typing: true, activate: false)
        orb.dismissChat()
        XCTAssertNil(model.faceHost.hubConversation.turn)
    }

    @MainActor
    func testDomainUpdateBubblesOverlayRenderingExclusionClickCoexistenceAndEscape() throws {
        let link = ConversationTestLink(conversationSupported: true, domainUpdatesSupported: true)
        let connection = HubConnection(account: HubAccount(store: ConversationTestStore()), link: link)
        connection.setLocalManagedPairing(try HubPairing.parse("""
            {"name":"Local router","hub":"\(String(repeating: "a", count: 64))","addresses":[]}
            """))
        connection.start()
        let model = ShellModel(testing: true, testingHubConnection: connection)
        model.finishOnboarding()
        let delegate = AppDelegate(model: model)
        delegate.installPendingDomainUpdatesSubscription(allowInTesting: true)
        defer {
            connection.stop()
            NSApp.windows.filter {
                ["softmax.update_bubbles", "softmax.face", "softmax.orb", "softmax.chat"].contains($0.identifier?.rawValue)
            }.forEach { $0.orderOut(nil) }
        }

        XCTAssertFalse(model.faceHost.visible)
        let mc1 = HubPendingDomainUpdate(domain: "minecraft", badge: .init(symbol: "M", label: "Minecraft"), count: 1)
        link.onConversation?(.presenceUpdate(revision: 1, activeApp: "computer", badge: nil, pendingUpdates: [mc1]))
        XCTAssertTrue(model.faceHost.visible, "unread arrival must surface Face silently when hidden")

        let bubblesPanel = try XCTUnwrap(NSApp.windows.first { $0.identifier?.rawValue == "softmax.update_bubbles" } as? NSPanel)
        XCTAssertTrue(bubblesPanel.isVisible)
        XCTAssertFalse(bubblesPanel.canBecomeKey)
        XCTAssertFalse(bubblesPanel.canBecomeMain)
        XCTAssertEqual(bubblesPanel.level, .floating)
        XCTAssertTrue(
            SoftmaxWindowExclusionRegistry.shared
                .currentExcludedWindowNumbers(includeApplicationWindows: false)
                .contains(bubblesPanel.windowNumber)
        )
        let hosting = try XCTUnwrap(bubblesPanel.contentView?.subviews.first)
        XCTAssertTrue(hosting.acceptsFirstMouse(for: nil))

        let faceController = FacePanelController(shell: model)
        faceController.show()
        defer { faceController.hide() }
        let activeReadout = "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb"
        model.faceHost.hubConversation.begin(activeReadout)
        faceController.handleGlobalEscape()
        XCTAssertNil(model.faceHost.hubConversation.turn)
        XCTAssertTrue(model.faceHost.visible, "third-party Escape must keep surfaced Face visible while bubbles remain unread")

        faceController.hide()
        model.orbEnabled = true
        let orbOverlay = OrbOverlay(model: model)
        let bubbles = DomainUpdateBubblesOverlay(model: model)
        let notes = RunningCompanionApp(bundleID: "com.apple.Notes", name: "Notes", pid: -1)
        let apps = CompanionAppContext(foreground: notes, running: [notes])
        bubbles.onLayoutChange = { orbOverlay.positionChat() }
        var opened: [RunningCompanionApp] = []
        bubbles.bringToFront = { opened.append($0) }
        defer { bubbles.shutdown(); orbOverlay.setVisible(false) }
        orbOverlay.overheadObstructionFrame = { bubbles.visibleFrame }
        orbOverlay.onGeometryChange = {
            bubbles.sync(apps: apps, updates: model.faceHost.pendingDomainUpdates, anchor: orbOverlay.orbFrame)
        }
        orbOverlay.setVisible(true)
        orbOverlay.showChat(voice: false, typing: false, activate: false)
        let chatPanel = try XCTUnwrap(NSApp.windows.first { $0.identifier?.rawValue == "softmax.chat" && $0.isVisible })
        XCTAssertEqual(bubbles.state.icons.map(\.id), [CompanionApps.computerID, "minecraft"])
        XCTAssertEqual(bubbles.state.icons.map(\.unread), [0, 1])
        XCTAssertNil(bubbles.state.unread, "an app in the background has a dot, not bubbles")
        let collapsedFrame = try XCTUnwrap(bubbles.visibleFrame)
        XCTAssertEqual(bubbles.isFloating, !NSWorkspace.shared.accessibilityDisplayShouldReduceMotion,
                       "the idle bob must run as a layer animation, not as SwiftUI redraws")
        bubbles.selectIcon(CompanionApps.computerID)
        XCTAssertEqual(opened, [notes], "clicking an icon brings its app forward")
        XCTAssertNil(bubbles.state.unread, "an icon without updates has nothing to show")
        bubbles.selectIcon("minecraft")
        XCTAssertEqual(bubbles.state.unread?.domain, "minecraft")
        XCTAssertFalse(bubbles.isFloating, "text holds still")
        XCTAssertTrue(link.consumedUpdates.isEmpty, "expanding must not start a readout")
        XCTAssertGreaterThan(try XCTUnwrap(bubbles.visibleFrame).height, collapsedFrame.height); bubbles.selectIcon("minecraft")
        XCTAssertNil(bubbles.state.unread)
        XCTAssertEqual(bubbles.visibleFrame, collapsedFrame)
        bubbles.selectIcon("minecraft")
        let crownFrame = try XCTUnwrap(bubbles.visibleFrame)
        if chatPanel.frame.minY >= crownFrame.minY {
            XCTAssertGreaterThanOrEqual(chatPanel.frame.minY, crownFrame.maxY, "chat halo must stack above crown bubbles")
        }
        let revBeforeMove = model.appControls.revision
        let orbPanel = try XCTUnwrap(NSApp.windows.first { $0.identifier?.rawValue == "softmax.orb" })
        orbOverlay.windowDidMove(Notification(name: NSWindow.didMoveNotification, object: orbPanel))
        XCTAssertEqual(model.appControls.revision, revBeforeMove, "orb drag must not churn appControls.revision")
        XCTAssertTrue(chatPanel.isVisible, "orb notifications must not tear down chat")

        bubbles.selectDomain("minecraft")
        XCTAssertNil(bubbles.state.unread)
        XCTAssertEqual(link.consumedUpdates.count, 1)
        XCTAssertNotNil(model.faceHost.hubConversation.turn)
        faceController.place {}
        XCTAssertTrue(faceController.watchesEscape, "the orb is Babybear too")
        faceController.handleGlobalEscape()
        XCTAssertNil(model.faceHost.hubConversation.turn)

        bubbles.sync(apps: apps, updates: [], anchor: nil)
        XCTAssertFalse(bubbles.isVisible)
        XCTAssertFalse(bubbles.isFloating, "a hidden panel must not keep animating")
    }

    @MainActor
    func testForegroundAppShowsDismissibleBubblesAndExpandsItsStack() throws {
        let link = ConversationTestLink(conversationSupported: true, domainUpdatesSupported: true)
        let connection = HubConnection(account: HubAccount(store: ConversationTestStore()), link: link)
        connection.setLocalManagedPairing(try HubPairing.parse("""
            {"name":"Local router","hub":"\(String(repeating: "a", count: 64))","addresses":[]}
            """))
        connection.start()
        defer { connection.stop() }
        let model = ShellModel(testing: true, testingHubConnection: connection)
        model.finishOnboarding()
        model.orbEnabled = true
        let bubbles = DomainUpdateBubblesOverlay(model: model)
        bubbles.bringToFront = { _ in }
        defer { bubbles.shutdown() }
        let game = RunningCompanionApp(bundleID: "java:minecraft-client", name: "java", pid: -1)
        let notes = RunningCompanionApp(bundleID: "com.apple.Notes", name: "Notes", pid: -1)
        var front = game
        let visible = try XCTUnwrap(NSScreen.main?.visibleFrame)
        let head = CGRect(x: visible.maxX - 80, y: visible.minY, width: 80, height: 80)
        func sync() {
            bubbles.sync(apps: .init(foreground: front, running: [game, notes], domains: ["minecraft"]),
                         updates: model.faceHost.pendingDomainUpdates, anchor: head)
        }
        func receive(_ ids: ClosedRange<Int>, revision: UInt64) {
            link.onConversation?(.presenceUpdate(revision: revision, activeApp: "minecraft", badge: nil, pendingUpdates: [
                .init(domain: "minecraft", badge: .init(symbol: "M", label: "Minecraft"), count: ids.count,
                      items: ids.reversed().map { .init(id: "\($0)", text: "Update \($0)") })
            ]))
            sync()
        }

        receive(1...1, revision: 1)
        XCTAssertEqual(bubbles.state.unread?.shown.map(\.text), ["Update 1"], "the app in front needs no click")
        let one = try XCTUnwrap(bubbles.visibleFrame)
        XCTAssertGreaterThan(one.height, CompanionIconLayout.rowHeight)
        XCTAssertGreaterThan(bubbles.state.iconOffset, 0, "icons stay over a head at the screen edge")

        receive(1...5, revision: 2)
        XCTAssertEqual(bubbles.state.unread?.shown.map(\.id), ["5", "4", "3"])
        XCTAssertEqual(bubbles.state.unread?.stacked, 2)
        let collapsed = try XCTUnwrap(bubbles.visibleFrame)
        XCTAssertGreaterThan(collapsed.height, one.height)
        bubbles.setStackExpanded(true)
        XCTAssertEqual(bubbles.state.unread?.shown.count, 5)
        XCTAssertGreaterThan(try XCTUnwrap(bubbles.visibleFrame).height, collapsed.height)

        bubbles.dismiss("4")
        sync()
        XCTAssertEqual(link.dismissedUpdates, ["4"])
        XCTAssertEqual(bubbles.state.unread?.shown.map(\.id), ["5", "3", "2", "1"], "the stack stays open")
        XCTAssertTrue(link.consumedUpdates.isEmpty, "closing a bubble must not start a reply")
        receive(1...5, revision: 3)
        XCTAssertEqual(bubbles.state.unread?.shown.count, 4, "a list sent before the router heard must not bring it back")
        link.failDismissals = true
        bubbles.dismiss("5")
        sync()
        XCTAssertEqual(bubbles.state.unread?.shown.first?.id, "5", "a failed dismissal stays visible")

        bubbles.selectIcon("minecraft")
        XCTAssertNil(bubbles.state.unread, "clicking the icon hides them")
        XCTAssertGreaterThan(bubbles.state.icons[0].unread, 0)
        bubbles.sync(apps: .init(foreground: game, running: [game, notes]), updates: [], anchor: head)
        sync()
        XCTAssertNil(bubbles.state.unread, "a router reconnect is not news")
        receive(1...6, revision: 4)
        XCTAssertEqual(bubbles.state.unread?.shown.first?.id, "6", "something new shows them again")
        front = notes
        sync()
        XCTAssertNil(bubbles.state.unread, "in the background it is a dot again")
        bubbles.selectIcon("minecraft")
        XCTAssertNotNil(bubbles.state.unread)
        bubbles.sync(apps: .init(foreground: notes, running: [game, notes]), updates: [], anchor: head)
        sync()
        XCTAssertNil(bubbles.state.unread, "a click on the icon shows only the updates of that moment")

        let screen = CGRect(x: 0, y: 0, width: 1200, height: 800)
        let middle = CGRect(x: 500, y: 340, width: 120, height: 120)
        let height = DomainUpdateBubblesLayout.visibleHeight(anchor: middle, in: screen)
        let size = DomainUpdateBubblesLayout.panelSize(icons: bubbles.state.icons, bubblesHeight: 900, visibleHeight: height)
        XCTAssertFalse(OrbGeometry.overheadFrame(anchor: middle, size: size, in: screen, gap: 0).intersects(middle),
                       "bubbles must not cover the head")
    }
}

/// A handler whose `slow` call waits until the test releases it.
@MainActor
private final class SlowTools {
    private(set) var started: [String] = []
    private(set) var finished: [String] = []
    private var released = false
    private var waiting: CheckedContinuation<Void, Never>?
    func perform(_ call: ComputerDomainBridge.Payload) async -> ComputerDomainBridge.Payload {
        let tool = call.value["capability"] as? String ?? ""
        started.append(tool)
        if tool == "slow", !released { await withCheckedContinuation { waiting = $0 } }
        finished.append(tool)
        return .init(value: [:])
    }
    func release() {
        released = true
        waiting?.resume()
        waiting = nil
    }
}

/// Bounded listener; peer reads time out so failures cannot hang XCTest.
@MainActor
final class ComputerTestSocket {
    let root: URL
    let listener: Int32
    init() throws {
        root = URL(fileURLWithPath: NSTemporaryDirectory()).appendingPathComponent("cb-" + UUID().uuidString.prefix(8))
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true,
                                                attributes: [.posixPermissions: 0o700])
        listener = Darwin.socket(AF_UNIX, SOCK_STREAM, 0)
        guard listener >= 0 else { throw ComputerDomainBridge.WireError.invalid }
        var address = sockaddr_un()
        address.sun_family = sa_family_t(AF_UNIX)
        address.sun_len = UInt8(MemoryLayout<sockaddr_un>.size)
        let path = root.appendingPathComponent("domains.sock").path
        guard path.utf8.count < 104 else { close(); throw ComputerDomainBridge.WireError.invalid }
        withUnsafeMutableBytes(of: &address.sun_path) { buffer in
            buffer.initializeMemory(as: UInt8.self, repeating: 0)
            buffer.copyBytes(from: Array(path.utf8))
        }
        let bound = withUnsafePointer(to: &address) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                Darwin.bind(listener, $0, socklen_t(MemoryLayout<sockaddr_un>.size))
            }
        }
        guard bound == 0, Darwin.listen(listener, 4) == 0,
              fcntl(listener, F_SETFL, O_NONBLOCK) == 0 else {
            close(); throw ComputerDomainBridge.WireError.invalid
        }
    }
    func close() {
        Darwin.close(listener)
        try? FileManager.default.removeItem(at: root)
    }
    /// What a detached peer handshake observed; plain values so no XCTest
    /// assertion runs off the main actor and a dead connection is not fatal.
    private struct Handshake: Sendable {
        var kind: String?
        var device: String?
    }

    func acceptRegistration(device: String, acknowledge: Bool = true) async throws -> Int32 {
        // The bridge retries by design (reconnect backoff, withheld-ack timeout), so a
        // connection can already be dead or reset by the time it is accepted. Hosted in
        // Softmax.app those stale attempts are common; a connection that cannot complete
        // the register frame is closed and the next one is accepted, bounded by the same
        // overall budget as before.
        let deadline = Date().addingTimeInterval(4)
        while Date() < deadline {
            let peer = Darwin.accept(listener, nil, nil)
            guard peer >= 0 else {
                try await Task.sleep(for: .milliseconds(10))
                continue
            }
            let handshake: Handshake? = await Task.detached {
                // Accepted sockets may inherit O_NONBLOCK from the non-blocking listener.
                let flags = fcntl(peer, F_GETFL)
                guard flags >= 0, fcntl(peer, F_SETFL, flags & ~O_NONBLOCK) == 0 else { return nil }
                var timeout = timeval(tv_sec: 1, tv_usec: 0)
                var noSignal: Int32 = 1
                // Best effort: setsockopt reports EINVAL once the peer has already gone
                // away; the framed read below then fails and the attempt is skipped.
                _ = setsockopt(peer, SOL_SOCKET, SO_RCVTIMEO, &timeout, socklen_t(MemoryLayout<timeval>.size))
                _ = setsockopt(peer, SOL_SOCKET, SO_SNDTIMEO, &timeout, socklen_t(MemoryLayout<timeval>.size))
                _ = setsockopt(peer, SOL_SOCKET, SO_NOSIGPIPE, &noSignal, socklen_t(MemoryLayout<Int32>.size))
                guard let register = try? ComputerDomainBridge.read(
                    fd: peer, deadline: Date().addingTimeInterval(1)) else { return nil }
                if acknowledge {
                    guard (try? ComputerDomainBridge.write(
                        ["kind": "registered", "domain": "computer"], fd: peer)) != nil else { return nil }
                }
                return Handshake(kind: register["kind"] as? String, device: register["device"] as? String)
            }.value
            guard let handshake else { Darwin.close(peer); continue }
            XCTAssertEqual(handshake.kind, "register")
            XCTAssertEqual(handshake.device, device)
            return peer
        }
        throw ComputerDomainBridge.WireError.invalid
    }
}
