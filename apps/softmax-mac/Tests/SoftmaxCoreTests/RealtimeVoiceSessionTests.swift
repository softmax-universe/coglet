import XCTest
import FaceMac
#if canImport(FoundationNetworking)
import FoundationNetworking
#endif
@testable import SoftmaxCore

@MainActor final class SessionSocketHarness {
    let socket = FakeSocket()
    var receive: (@MainActor (String) -> Void)?
    var disconnected: (@MainActor () -> Void)?
    var requests = 0
    func make(_ request: URLRequest, _ receive: @escaping @MainActor (String) -> Void,
              _ disconnected: @escaping @MainActor () -> Void) -> any RealtimeSocket {
        requests += 1; self.receive = receive; self.disconnected = disconnected; return socket
    }
}
@MainActor private final class RenderProbe: FacePlaybackDevice {
    var renderedFrames: Int64 = 0
    var completion: (@MainActor () -> Void)?
    func schedule(_ frame: PCMFrame, completion: @escaping @MainActor () -> Void) throws { self.completion = completion }
    func stop() { renderedFrames = 0 }
}

@MainActor final class RealtimeVoiceSessionTests: XCTestCase, @unchecked Sendable {
    private func frames(count: Int = 7200, rate: Double = 24_000) -> [PCMFrame] {
        [PCMFrame(samples: Array(repeating: 0.25, count: count), sampleRate: rate, timestamp: 0)]
    }
    private func utterance(_ operation: UInt64 = 1) -> Utterance {
        Utterance(operationID: operation, frames: frames(), startedAt: 0, endedAt: 0.3)
    }
    private func session(_ harness: SessionSocketHarness, route: VoiceRoute = .openaiRealtime) -> RealtimeVoiceSession {
        let source = FakeTokens(result: .success(.init(route: route, token: "ephemeral-test", expiresAt: Date().addingTimeInterval(100), model: "test")))
        return RealtimeVoiceSession(manager: RealtimeSessionManager(preferred: route, tokens: source), sockets: harness.make)
    }
    private func settle(_ harness: SessionSocketHarness) async {
        for _ in 0..<1000 {
            if harness.receive != nil { return }
            await Task.yield()
        }
        XCTFail("provider setup did not install its deterministic socket callback")
    }

    func testHandsFreeBargeInKeepsAdmittedSocketAndCaptureOpenForBothRoutes() async throws {
        for route in [VoiceRoute.openaiRealtime, .geminiLive] {
            let h = SessionSocketHarness(), voice = session(h, route: route)
            voice.requiresSessionAdmission = true
            voice.warm(); await settle(h)
            h.receive?(route == .openaiRealtime ? "{\"type\":\"session.updated\"}" : "{\"setupComplete\":{}}")
            voice.openSpeechSession(id: "hands-free", route: route.rawValue) { XCTAssertTrue($0) }
            voice.begin(operation: 1); voice.submit(utterance())
            let generation = voice.incarnation
            voice.interrupt(); voice.begin(operation: 2)
            h.receive?(route == .openaiRealtime ? "{\"type\":\"response.done\"}" : "{\"serverContent\":{\"turnComplete\":true}}")
            voice.liveFrame(frames()[0], operation: 2)
            XCTAssertEqual(voice.incarnation, generation)
            XCTAssertEqual(voice.admittedSession, "hands-free")
            XCTAssertFalse(h.socket.closed); XCTAssertEqual(h.requests, 1)
        }
    }
    func testGeminiBargeInUploadsBeforeOldTerminalButDiscardsOldOutput() async {
        let h = SessionSocketHarness(), voice = session(h, route: .geminiLive)
        voice.requiresSessionAdmission = true
        voice.warm(); await settle(h); h.receive?("{\"setupComplete\":{}}")
        voice.openSpeechSession(id: "hands-free", route: VoiceRoute.geminiLive.rawValue) { XCTAssertTrue($0) }
        voice.begin(operation: 1); voice.submit(utterance())
        let generation = voice.incarnation
        var replies: [UInt64] = [], audio = 0, events = 0, finished = 0
        voice.onReplyText = { _, operation in replies.append(operation) }
        voice.onAudio = { _ in audio += 1 }
        voice.onEvent = { _ in events += 1 }
        voice.onTurnFinished = { finished += 1 }
        voice.interrupt(); voice.begin(operation: 2)
        let before = h.socket.sent.count
        voice.liveFrame(frames()[0], operation: 2)
        let interruptionFrames = h.socket.sent.dropFirst(before).compactMap { $0["realtimeInput"] as? [String: Any] }
        XCTAssertTrue(interruptionFrames.contains { $0["audio"] != nil }, "server VAD must hear new speech before the old reply ends")
        let afterLive = h.socket.sent.count
        voice.submit(utterance(2))
        XCTAssertEqual(h.socket.sent.count, afterLive, "commit waits for the old output fence")
        let starts = events
        h.receive?("{\"serverContent\":{\"outputTranscription\":{\"text\":\"old\"},\"modelTurn\":{\"parts\":[{\"inlineData\":{\"data\":\"AAA=\"}}]}}}")
        h.receive?("{\"toolCall\":{\"functionCalls\":[{\"id\":\"stale\",\"name\":\"face.look\",\"args\":{}}]}}")
        XCTAssertTrue(replies.isEmpty); XCTAssertEqual(audio, 0); XCTAssertEqual(events, starts)
        XCTAssertEqual(finished, 0)
        h.receive?("{\"serverContent\":{\"interrupted\":true}}")
        XCTAssertEqual(h.socket.sent.count, afterLive + 1, "only audioStreamEnd remains; do not resend the uploaded prefix")
        XCTAssertEqual((h.socket.sent.last?["realtimeInput"] as? [String: Any])?["audioStreamEnd"] as? Bool, true)
        h.receive?("{\"serverContent\":{\"outputTranscription\":{\"text\":\"new\"},\"turnComplete\":true}}")
        XCTAssertEqual(replies, [2]); XCTAssertEqual(finished, 1)
        XCTAssertEqual(voice.incarnation, generation); XCTAssertEqual(voice.admittedSession, "hands-free")
        XCTAssertFalse(h.socket.closed); XCTAssertEqual(h.requests, 1)
        voice.close()
    }
    func testGeminiBargeInDrainsBareOldTerminalThenKeepsTranscriptOnlyReply() async {
        let h = SessionSocketHarness(), voice = session(h, route: .geminiLive)
        voice.requiresSessionAdmission = true
        voice.warm(); await settle(h); h.receive?("{\"setupComplete\":{}}")
        voice.openSpeechSession(id: "hands-free", route: VoiceRoute.geminiLive.rawValue) { XCTAssertTrue($0) }
        voice.begin(operation: 1); voice.submit(utterance())
        var replies: [String] = [], operations: [UInt64] = [], finished = 0
        voice.onReplyText = { replies.append($0); operations.append($1) }
        voice.onTurnFinished = { finished += 1 }
        voice.interrupt(); voice.begin(operation: 2); voice.submit(utterance(2))
        h.receive?("{\"serverContent\":{\"interrupted\":true}}")
        h.receive?("{\"serverContent\":{\"turnComplete\":true}}")
        XCTAssertTrue(replies.isEmpty); XCTAssertEqual(finished, 0, "old terminal cannot finish the replacement")
        h.receive?("{\"serverContent\":{\"outputTranscription\":{\"text\":\"new\"}}}")
        XCTAssertEqual(replies, ["new"]); XCTAssertEqual(operations, [2]); XCTAssertEqual(finished, 0)
        h.receive?("{\"serverContent\":{\"turnComplete\":true}}")
        XCTAssertEqual(finished, 1)
        XCTAssertEqual(voice.admittedSession, "hands-free"); XCTAssertEqual(h.requests, 1)
        XCTAssertFalse(h.socket.closed)
        voice.close()
    }
    func testGeminiBargeInModelTurnStartsReplacementBeforeItsSeparateTerminal() async {
        let h = SessionSocketHarness(), voice = session(h, route: .geminiLive)
        voice.warm(); await settle(h); h.receive?("{\"setupComplete\":{}}")
        voice.begin(operation: 1); voice.submit(utterance())
        var replies: [UInt64] = [], finished = 0
        voice.onReplyText = { _, operation in replies.append(operation) }
        voice.onTurnFinished = { finished += 1 }
        voice.interrupt(); voice.begin(operation: 2); voice.submit(utterance(2))
        h.receive?("{\"serverContent\":{\"interrupted\":true}}")
        h.receive?("{\"serverContent\":{\"modelTurn\":{\"parts\":[]}}}")
        h.receive?("{\"serverContent\":{\"outputTranscription\":{\"text\":\"new\"}}}")
        XCTAssertEqual(replies, [2]); XCTAssertEqual(finished, 0)
        h.receive?("{\"serverContent\":{\"turnComplete\":true}}")
        XCTAssertEqual(finished, 1, "fresh model turn clears the stale-terminal fence")
        voice.close()
    }
    func testGeminiBargeInSwallowsBareOldCompletionAfterLateTranscription() async {
        let h = SessionSocketHarness(), voice = session(h, route: .geminiLive)
        voice.requiresSessionAdmission = true
        voice.warm(); await settle(h); h.receive?("{\"setupComplete\":{}}")
        voice.openSpeechSession(id: "hands-free", route: VoiceRoute.geminiLive.rawValue) { XCTAssertTrue($0) }
        voice.begin(operation: 1); voice.submit(utterance())
        var finished = 0
        voice.onTurnFinished = { finished += 1 }
        voice.interrupt(); voice.begin(operation: 2); voice.submit(utterance(2))
        h.receive?("{\"serverContent\":{\"interrupted\":true}}")
        // Transcriptions are unordered: one alone does not prove the new reply began.
        h.receive?("{\"serverContent\":{\"outputTranscription\":{\"text\":\"late\"}}}")
        h.receive?("{\"serverContent\":{\"turnComplete\":true}}")
        XCTAssertEqual(finished, 0, "the old completion cannot finish the replacement")
        h.receive?("{\"serverContent\":{\"turnComplete\":true}}")
        XCTAssertEqual(finished, 1)
        voice.close()
    }
    func testConversationModeRequiresExplicitDelegation() {
        XCTAssertTrue(RealtimeVoiceSession.usesTextTurns(remote: true, delegatesLiveVoiceToFace: false))
        XCTAssertFalse(RealtimeVoiceSession.usesTextTurns(remote: true, delegatesLiveVoiceToFace: true))
        XCTAssertFalse(RealtimeVoiceSession.usesTextTurns(remote: false, delegatesLiveVoiceToFace: false))
    }
    func testAdmittedInjectionModesStableSessionAndCloseForBothProviders() async {
        for route in [VoiceRoute.openaiRealtime, .geminiLive] {
            let h = SessionSocketHarness(), voice = session(h, route: route)
            voice.requiresSessionAdmission = true
            voice.warm(); await settle(h)
            h.receive?(route == .openaiRealtime ? "{\"type\":\"session.updated\"}" : "{\"setupComplete\":{}}")
            let id = String(repeating: "a", count: 32)
            voice.openSpeechSession(id: id, route: route.rawValue) { XCTAssertTrue($0) }
            var closed: [String] = [], audio = 0
            voice.onSessionClosed = { closed.append($0) }
            voice.onAudio = { _ in audio += 1 }
            let before = h.socket.sent.count
            XCTAssertFalse(voice.injectContext(session: "stale", eventID: "0", text: "No", mode: .passive))
            XCTAssertEqual(h.socket.sent.count, before)
            XCTAssertTrue(voice.injectContext(session: id, eventID: "1", text: "Context", mode: .passive))
            if route == .openaiRealtime { XCTAssertEqual(h.socket.types.last, "conversation.item.create") }
            else { XCTAssertEqual((h.socket.sent.last?["clientContent"] as? [String: Any])?["turnComplete"] as? Bool, false) }
            XCTAssertTrue(voice.injectContext(session: id, eventID: "2", text: "Speak", mode: .whenIdle))
            let count = h.socket.sent.count
            XCTAssertTrue(voice.injectContext(session: id, eventID: "3", text: "Later", mode: .whenIdle))
            XCTAssertEqual(h.socket.sent.count, count)
            h.receive?(route == .openaiRealtime ? "{\"type\":\"response.done\"}" : "{\"serverContent\":{\"turnComplete\":true}}")
            XCTAssertGreaterThan(h.socket.sent.count, count)
            XCTAssertTrue(voice.injectContext(session: id, eventID: "4", text: "Interrupt", mode: .interrupt))
            XCTAssertEqual(voice.admittedSession, id)
            XCTAssertFalse(h.socket.closed)
            if route == .openaiRealtime { XCTAssertTrue(h.socket.types.contains("response.cancel")) }
            let terminal = route == .openaiRealtime ? "{\"type\":\"response.done\"}" : "{\"serverContent\":{\"interrupted\":true}}"
            h.receive?(terminal)
            let delta = route == .openaiRealtime
                ? "{\"type\":\"response.output_audio.delta\",\"item_id\":\"injected\",\"delta\":\"AAA=\"}"
                : "{\"serverContent\":{\"modelTurn\":{\"parts\":[{\"inlineData\":{\"data\":\"AAA=\"}}]}}}"
            h.receive?(delta)
            XCTAssertEqual(audio, 1, "admitted injection plays without a PTT turn")
            voice.playbackEnded(cancelled: false)
            voice.begin(operation: 1); voice.cancelTurn()
            XCTAssertEqual(voice.admittedSession, id)
            XCTAssertFalse(h.socket.closed)
            voice.begin(operation: 2); voice.interrupt()
            XCTAssertEqual(voice.admittedSession, id)
            h.disconnected?()
            XCTAssertEqual(closed, [id])
            voice.close(); XCTAssertEqual(closed, [id])
            XCTAssertFalse(voice.injectContext(session: id, eventID: "5", text: "Stale", mode: .whenIdle))
        }
    }

    func testInjectionQueueIsBoundedAndDoesNotPlayPrewarmOutput() async {
        let h = SessionSocketHarness(), voice = session(h)
        voice.warm(); await settle(h); h.receive?("{\"type\":\"session.updated\"}")
        var audio = 0
        voice.onAudio = { _ in audio += 1 }
        h.receive?("{\"type\":\"response.output_audio.delta\",\"item_id\":\"unsolicited\",\"delta\":\"AAA=\"}")
        XCTAssertEqual(audio, 0)
        let id = String(repeating: "c", count: 32)
        voice.openSpeechSession(id: id, route: VoiceRoute.openaiRealtime.rawValue) { XCTAssertTrue($0) }
        XCTAssertTrue(voice.injectContext(session: id, eventID: "first", text: "First", mode: .whenIdle))
        for n in 0..<16 {
            XCTAssertTrue(voice.injectContext(session: id, eventID: "queued-\(n)", text: "Later", mode: .whenIdle))
        }
        XCTAssertFalse(voice.injectContext(session: id, eventID: "overflow", text: "No", mode: .whenIdle))
        let before = h.socket.sent.count
        XCTAssertTrue(voice.injectContext(session: id, eventID: "first", text: "First", mode: .whenIdle))
        XCTAssertEqual(h.socket.sent.count, before)
        voice.close()
    }

    func testReadyProviderCannotReceiveAudioUntilSDKAdmittedSessionOpen() async {
        let h = SessionSocketHarness(), voice = session(h)
        voice.requiresSessionAdmission = true
        voice.begin(operation: 1); await settle(h)
        h.receive?("{\"type\":\"session.updated\"}")
        voice.submit(utterance())
        XCTAssertFalse(h.socket.types.contains("input_audio_buffer.append"))
        var accepted = false
        voice.openSpeechSession(id: String(repeating: "a", count: 32), route: VoiceRoute.openaiRealtime.rawValue) { accepted = $0 }
        XCTAssertTrue(accepted)
        XCTAssertEqual(h.socket.types.filter { $0 == "input_audio_buffer.commit" }.count, 1)
        voice.close()
        XCTAssertFalse(voice.workResult(call: "old", status: "succeeded", value: ["summary": "stale"]))
    }

    func testEitherSelectedCloudRouteIsAdmittedAndOtherRouteIsNot() async {
        // speech.start carries the user-selected route, so the runtime's session-open
        // names whichever cloud provider is preferred; admission follows that choice.
        for (route, other) in [(VoiceRoute.openaiRealtime, VoiceRoute.geminiLive), (.geminiLive, .openaiRealtime)] {
            let h = SessionSocketHarness(), voice = session(h, route: route)
            voice.requiresSessionAdmission = true
            voice.begin(operation: 1); await settle(h)
            h.receive?(route == .geminiLive ? "{\"setupComplete\":{}}" : "{\"type\":\"session.updated\"}")
            voice.submit(utterance())
            var staleAccepted = true, accepted = false
            voice.openSpeechSession(id: String(repeating: "c", count: 32), route: other.rawValue) { staleAccepted = $0 }
            XCTAssertFalse(staleAccepted)
            voice.openSpeechSession(id: String(repeating: "c", count: 32), route: route.rawValue) { accepted = $0 }
            XCTAssertTrue(accepted)
            voice.close()
        }
    }

    func testSetupIncludesLocalDateTimeAndTimezoneForBothCloudRoutes() async {
        for route in [VoiceRoute.openaiRealtime, .geminiLive] {
            let h = SessionSocketHarness(), voice = session(h, route: route)
            voice.warm(); await settle(h)
            let setup = h.socket.sent.first!
            let instructions: String?
            if route == .geminiLive {
                let body = setup["setup"] as? [String: Any]
                let system = body?["systemInstruction"] as? [String: Any]
                instructions = (system?["parts"] as? [[String: Any]])?.first?["text"] as? String
            } else {
                instructions = (setup["session"] as? [String: Any])?["instructions"] as? String
            }
            XCTAssertTrue(instructions?.contains("Babybear") == true)
            XCTAssertTrue(instructions?.contains(TimeZone.current.identifier) == true)
            XCTAssertTrue(instructions?.contains("Current local date/time at session start:") == true)
            voice.close()
        }
    }

    func testWarmDoesNotSendInputAndWaitsForProviderReady() async {
        let h = SessionSocketHarness()
        let voice = session(h)
        voice.warm(); await settle(h)
        XCTAssertEqual(h.socket.types, ["session.update"])
        voice.warm(); await settle(h)
        XCTAssertEqual(h.requests, 1, "setup in progress is not a second socket")
        voice.begin(operation: 1); voice.submit(utterance())
        XCTAssertFalse(h.socket.types.contains("input_audio_buffer.append"))
        h.receive?("{\"type\":\"session.updated\"}")
        XCTAssertEqual(h.socket.types.filter { $0 == "input_audio_buffer.commit" }.count, 1)
        XCTAssertEqual(h.socket.types.last, "response.create")
        XCTAssertEqual(h.socket.types.filter { $0 == "input_audio_buffer.append" }.count, 3)
        voice.close()
    }
    func testSetupFailureWhileKeyHeldPreservesLocalRelease() async {
        let h = SessionSocketHarness()
        let s = session(h)
        var fallback: [Utterance] = []
        s.onFallback = { fallback.append($0) }
        s.begin(operation: 1); await settle(h); h.disconnected?()
        s.submit(utterance())
        XCTAssertEqual(fallback.count, 1)
        XCTAssertEqual(s.route, .localMac)
        XCTAssertFalse(h.socket.types.contains("input_audio_buffer.append"))
        s.close()
    }
    func testFailedSubmittedTurnNeverReplaysAudioLocally() async {
        let h = SessionSocketHarness()
        let voice = session(h)
        var fallbacks = 0, lost = 0
        voice.onFallback = { _ in fallbacks += 1 }
        voice.onTurnLost = { lost += 1 }
        voice.begin(operation: 1); await settle(h)
        h.receive?("{\"type\":\"session.updated\"}"); voice.submit(utterance())
        h.disconnected?()
        XCTAssertEqual(lost, 1, "the person must hear that this turn went nowhere")
        XCTAssertEqual(fallbacks, 0, "submitted cloud work may already have effects")
        XCTAssertEqual(voice.route, .localMac)
    }
    func testDropAfterAFinishedReplyLosesNothing() async {
        let h = SessionSocketHarness()
        let voice = session(h)
        var lost = 0
        voice.onTurnLost = { lost += 1 }
        voice.begin(operation: 1); await settle(h)
        h.receive?("{\"type\":\"session.updated\"}"); voice.submit(utterance())
        h.receive?("{\"type\":\"response.done\"}")
        h.disconnected?()
        XCTAssertEqual(lost, 0)
    }
    func testFailedReplyIsReportedAsALostTurn() async {
        let h = SessionSocketHarness()
        let voice = session(h)
        var lost = 0, fallbacks = 0
        voice.onTurnLost = { lost += 1 }
        voice.onFallback = { _ in fallbacks += 1 }
        voice.begin(operation: 1); await settle(h)
        h.receive?("{\"type\":\"session.updated\"}"); voice.submit(utterance())
        h.receive?("{\"type\":\"response.done\",\"response\":{\"status\":\"failed\"}}")
        XCTAssertEqual(lost, 1, "the person must hear that this turn went nowhere")
        XCTAssertEqual(fallbacks, 0, "submitted cloud work may already have effects")
    }
    func testSpokenReplyTranscriptIsReportedVerbatimForBothProviders() async {
        for (route, ready, fragments) in [
            (VoiceRoute.openaiRealtime, "{\"type\":\"session.updated\"}",
             ["{\"type\":\"response.output_audio_transcript.delta\",\"delta\":\"Good\"}",
              "{\"type\":\"response.output_audio_transcript.delta\",\"delta\":\" morning\"}"]),
            (.geminiLive, "{\"setupComplete\":{}}",
             ["{\"serverContent\":{\"outputTranscription\":{\"text\":\"Good\"}}}",
              "{\"serverContent\":{\"outputTranscription\":{\"text\":\" morning\"}}}"])
        ] {
            let h = SessionSocketHarness(), voice = session(h, route: route)
            var text = "", operations: Set<UInt64> = []
            voice.onReplyText = { text += $0; operations.insert($1) }
            voice.begin(operation: 7); await settle(h)
            h.receive?(ready); voice.submit(utterance(7))
            for fragment in fragments { h.receive?(fragment) }
            XCTAssertEqual(text, "Good morning"); XCTAssertEqual(operations, [7])
            voice.close()
        }
    }
    func testCloseFencesLateProviderAudioAndTools() async {
        let h = SessionSocketHarness()
        let voice = session(h)
        var events = 0, audio = 0
        voice.onEvent = { _ in events += 1 }; voice.onAudio = { _ in audio += 1 }
        voice.begin(operation: 1); await settle(h)
        let callback = h.receive
        voice.close()
        let before = events
        callback?("{\"type\":\"response.output_audio.delta\",\"item_id\":\"old\",\"delta\":\"AAA=\"}")
        XCTAssertEqual(events, before); XCTAssertEqual(audio, 0)
        XCTAssertFalse(voice.toolResult(call: "unknown", status: "started"))
    }
    func testObservedRendererSamplesBeforeClockResetAndCompletion() async throws {
        let native = RenderProbe()
        let device = ObservedFacePlayback(device: native)
        var reported: [Int64] = []
        device.onRendered = { reported.append($0) }
        try device.schedule(frames()[0]) {}
        native.renderedFrames = 1200; device.sample()
        native.renderedFrames = 2400; device.stop()
        XCTAssertEqual(reported, [1200, 2400]); XCTAssertEqual(native.renderedFrames, 0)
        native.completion?() // queued callback after stop is fenced
        XCTAssertEqual(reported, [1200, 2400])
    }
    func testBargeInReportsOnlyRenderedFramesAndNewCaptureIdentity() async throws {
        let h = SessionSocketHarness()
        let s = session(h)
        var events: [SpeechSessionEvent] = []
        s.onEvent = { events.append($0) }
        s.onAudio = { _ in } // Receiving audio is not evidence it was heard.
        s.begin(operation: 1); await settle(h)
        h.receive?("{\"type\":\"session.updated\"}")
        s.submit(utterance())
        let data = try JSONSerialization.data(withJSONObject: ["type": "response.output_audio.delta", "item_id": "provider-item",
            "delta": Data(repeating: 0, count: 144000).base64EncodedString()])
        h.receive?(String(decoding: data, as: UTF8.self))
        s.onStopAudio = { s.renderedFrames(28_800) }
        s.interrupt()
        let truncate = h.socket.sent.first { $0["type"] as? String == "conversation.item.truncate" }
        XCTAssertEqual(truncate?["audio_end_ms"] as? Int, 1200)
        s.onStopAudio = nil
        s.begin(operation: 2)
        guard case .start(let id, _)? = events.suffix(3).first,
              case .bargeIn(let bargeID, _, _, let played, _, _)? = events.suffix(2).first else {
            return XCTFail("capture start must precede barge-in")
        }
        XCTAssertEqual(id, bargeID); XCTAssertEqual(played, 1200)
        s.close()
    }
    // MARK: Live capture streaming, timing and interruption ordering

    private func captureFrames(chunks: Int, size: Int = 480, start: Double = 100, rate: Double = 24_000) -> [PCMFrame] {
        (0..<chunks).map { index in
            PCMFrame(samples: (0..<size).map { Float(($0 + index * size) % 50) / 100 }, sampleRate: rate,
                     timestamp: start + Double(index * size) / rate)
        }
    }
    private func appended(_ h: SessionSocketHarness) -> Data {
        h.socket.sent.compactMap { event -> Data? in
            if event["type"] as? String == "input_audio_buffer.append" { return (event["audio"] as? String).flatMap { Data(base64Encoded: $0) } }
            if let input = event["realtimeInput"] as? [String: Any], let audio = input["audio"] as? [String: Any] {
                return (audio["data"] as? String).flatMap { Data(base64Encoded: $0) }
            }
            return nil
        }.reduce(into: Data()) { $0 += $1 }
    }
    private func readyAdmitted(_ route: VoiceRoute) async -> (SessionSocketHarness, RealtimeVoiceSession) {
        let h = SessionSocketHarness(), voice = session(h, route: route)
        voice.requiresSessionAdmission = true
        voice.begin(operation: 1); await settle(h)
        h.receive?(route == .geminiLive ? "{\"setupComplete\":{}}" : "{\"type\":\"session.updated\"}")
        return (h, voice)
    }

    func testLiveCaptureUploadsOnlyAfterAdmissionBeforeReleaseThenCommitsRemainderOnce() async throws {
        for route in [VoiceRoute.openaiRealtime, .geminiLive] {
            let (h, voice) = await readyAdmitted(route)
            let all = captureFrames(chunks: 10)
            for frame in all.prefix(3) { voice.liveFrame(frame, operation: 1) }
            XCTAssertEqual(appended(h).count, 0, "\(route): provider ready but SDK admission pending")
            voice.openSpeechSession(id: String(repeating: "a", count: 32), route: route.rawValue) { _ in }
            XCTAssertGreaterThan(appended(h).count, 0, "\(route): buffered frames upload on admission while key is held")
            for frame in all[3..<7] { voice.liveFrame(frame, operation: 1) }
            let beforeRelease = appended(h).count
            XCTAssertFalse(h.socket.sent.contains { ["input_audio_buffer.commit", "response.create"].contains($0["type"] as? String ?? "") })
            XCTAssertNil(h.socket.sent.first { ($0["realtimeInput"] as? [String: Any])?["audioStreamEnd"] != nil })
            // Release: authoritative utterance contains every captured frame, including live ones.
            voice.submit(Utterance(operationID: 1, frames: all, startedAt: 100, endedAt: 100.2))
            var reference = RealtimePCMEncoder(rate: route == .geminiLive ? 16_000 : 24_000)
            let expected = all.reduce(into: Data()) { $0 += reference.encode($1) }
            XCTAssertEqual(appended(h), expected, "\(route): no duplicate, dropped or reordered audio")
            XCTAssertGreaterThan(appended(h).count, beforeRelease)
            let commits = h.socket.sent.filter {
                $0["type"] as? String == "input_audio_buffer.commit" || ($0["realtimeInput"] as? [String: Any])?["audioStreamEnd"] != nil
            }
            XCTAssertEqual(commits.count, 1)
            voice.submit(Utterance(operationID: 1, frames: all, startedAt: 100, endedAt: 100.2))
            XCTAssertEqual(appended(h), expected, "second release cannot re-upload")
            voice.close()
        }
    }
    func testLiveGapStopsStreamingAndReleaseFillsFromCursorWithoutDuplicates() async {
        let (h, voice) = await readyAdmitted(.openaiRealtime)
        let all = captureFrames(chunks: 8)
        voice.openSpeechSession(id: String(repeating: "b", count: 32), route: VoiceRoute.openaiRealtime.rawValue) { _ in }
        voice.liveFrame(all[0], operation: 1); voice.liveFrame(all[1], operation: 1)
        voice.liveFrame(all[4], operation: 1)  // bounded stream dropped 2 and 3
        voice.liveFrame(all[5], operation: 1)  // never uploaded after a gap
        voice.liveFrame(all[0], operation: 99) // stale operation
        voice.submit(Utterance(operationID: 1, frames: all, startedAt: 100, endedAt: 100.2))
        var reference = RealtimePCMEncoder(rate: 24_000)
        XCTAssertEqual(appended(h), all.reduce(into: Data()) { $0 += reference.encode($1) })
        voice.close()
    }
    func testLiveAudioIsNeverUploadedBeforeProviderReadyOrWithoutCloudRoute() async {
        let h = SessionSocketHarness(), voice = session(h)
        voice.begin(operation: 1); await settle(h)
        for frame in captureFrames(chunks: 3) { voice.liveFrame(frame, operation: 1) }
        XCTAssertEqual(appended(h).count, 0)
        h.receive?("{\"type\":\"session.updated\"}")
        XCTAssertGreaterThan(appended(h).count, 0, "ready flushes the bounded buffer")
        voice.close()
        let local = RealtimeVoiceSession(manager: RealtimeSessionManager(preferred: .localMac, tokens: FakeTokens(result: .failure(URLError(.notConnectedToInternet)))), sockets: h.make)
        local.begin(operation: 1); local.liveFrame(captureFrames(chunks: 1)[0], operation: 1)
        XCTAssertEqual(h.requests, 1, "local route opens no provider socket")
    }
    func testMisalignedLiveOriginFailsClosedToLocalFallbackAndNeverCommits() async {
        let (h, voice) = await readyAdmitted(.openaiRealtime)
        var fallback: [Utterance] = []
        voice.onFallback = { fallback.append($0) }
        let all = captureFrames(chunks: 4)
        voice.openSpeechSession(id: String(repeating: "c", count: 32), route: VoiceRoute.openaiRealtime.rawValue) { _ in }
        voice.liveFrame(all[1], operation: 1)  // frame 0 was lost: wrong origin
        voice.submit(Utterance(operationID: 1, frames: all, startedAt: 100, endedAt: 100.2))
        XCTAssertFalse(h.socket.types.contains("input_audio_buffer.commit"))
        XCTAssertEqual(fallback.count, 1)
    }
    func testActualMilestonesAreMonotonicRedactedAndShowUploadBeforeKeyUp() async throws {
        final class Clock: @unchecked Sendable { var ns: UInt64 = 5_000_000_000 }
        let c = Clock(), h = SessionSocketHarness()
        let source = FakeTokens(result: .success(.init(route: .openaiRealtime, token: "ephemeral-secret", expiresAt: Date().addingTimeInterval(100), model: "test")))
        let voice = RealtimeVoiceSession(manager: RealtimeSessionManager(preferred: .openaiRealtime, tokens: source),
                                         timing: TurnTimingRecorder(clock: { c.ns }), sockets: h.make)
        var lines: [String] = []
        voice.onTiming = { lines.append($0) }
        voice.onAudio = { _ in }
        voice.mark(.firstUpload); XCTAssertTrue(lines.isEmpty)
        voice.mark(.keyDown); c.ns += 20_000_000; voice.mark(.captureStart)
        voice.begin(operation: 1); await settle(h)
        h.receive?("{\"type\":\"session.updated\"}")
        c.ns += 100_000_000; voice.liveFrame(captureFrames(chunks: 1)[0], operation: 1)
        c.ns += 600_000_000; voice.mark(.keyUp)
        voice.submit(Utterance(operationID: 1, frames: captureFrames(chunks: 3), startedAt: 100, endedAt: 100.1))
        c.ns += 300_000_000
        let delta = try JSONSerialization.data(withJSONObject: ["type": "response.output_audio.delta", "item_id": "i", "delta": Data(count: 480).base64EncodedString()])
        h.receive?(String(decoding: delta, as: UTF8.self))
        c.ns += 400_000_000; voice.playbackEnded(cancelled: false)
        XCTAssertEqual(voice.timing.diagnostics,
            "key_down=0ms capture_start=20ms first_upload=120ms key_up=720ms first_audio=1020ms playback_end=1420ms")
        XCTAssertEqual(lines.last, voice.timing.diagnostics)
        XCTAssertFalse(lines.joined().contains("ephemeral-secret"))
        voice.close()
    }
    func testInterruptionOrderingCancelsThenTruncatesAtRenderedMsAndFencesLateAudio() async throws {
        let (h, voice) = await readyAdmitted(.openaiRealtime)
        var order: [String] = []
        voice.onEvent = { order.append("event:\(Self.name($0))") }
        voice.onAudio = { _ in }
        voice.onFence = { _ in order.append("fence") }
        voice.openSpeechSession(id: String(repeating: "d", count: 32), route: VoiceRoute.openaiRealtime.rawValue) { _ in }
        voice.submit(Utterance(operationID: 1, frames: captureFrames(chunks: 3), startedAt: 100, endedAt: 100.1))
        let received = try JSONSerialization.data(withJSONObject: ["type": "response.output_audio.delta", "item_id": "item-1",
            "delta": Data(count: 96_000).base64EncodedString()]) // 2000 ms received
        h.receive?(String(decoding: received, as: UTF8.self))
        voice.renderedFrames(12_000) // 500 ms actually rendered before the interruption
        let callback = h.receive
        voice.onStopAudio = {
            order.append("stop_audio"); voice.renderedFrames(14_400) // final sample inside the stop path: 600 ms
        }
        let sentBefore = h.socket.sent.count; order = []
        voice.interrupt()
        let after = h.socket.sent.dropFirst(sentBefore).compactMap { $0["type"] as? String }
        XCTAssertEqual(after, ["response.cancel", "conversation.item.truncate"])
        let truncate = h.socket.sent.last { $0["type"] as? String == "conversation.item.truncate" }
        XCTAssertEqual(truncate?["audio_end_ms"] as? Int, 600, "rendered, not received (2000 ms) or earlier sampled (500 ms)")
        XCTAssertEqual(truncate?["item_id"] as? String, "item-1")
        XCTAssertFalse(h.socket.closed, "cancel/truncate must not retire the live socket")
        XCTAssertEqual(order.first, "stop_audio", "renderer stops/samples before any provider cancellation event")
        XCTAssertFalse(order.contains("fence"), "turn cancellation preserves session custody")
        let count = h.socket.sent.count, events = order.count
        callback?(String(decoding: received, as: UTF8.self))
        callback?("{\"type\":\"response.done\"}")
        XCTAssertEqual(h.socket.sent.count, count); XCTAssertEqual(order.count, events, "cancelled response is discarded until response.done")
        // The next press reports start, then barge_in(played_ms), then stopped position, in that order.
        order = []; voice.onStopAudio = nil
        voice.begin(operation: 2)
        XCTAssertEqual(order, ["event:start", "event:barge_in", "event:position"])
        voice.close()
    }
    private static func name(_ event: SpeechSessionEvent) -> String {
        switch event {
        case .start: return "start"
        case .bargeIn: return "barge_in"
        case .position: return "position"
        default: return "other"
        }
    }
    func testProcessTokenRequestCorrelatesReceiptOverActualPipes() async throws {
        guard FileManager.default.isExecutableFile(atPath: "/usr/bin/python3") else { throw XCTSkip("Python fixture unavailable") }
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent("s1-token-test-" + UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let helper = directory.appendingPathComponent("fixture")
        let script = """
        #!/usr/bin/python3
        import sys,json,time
        json.loads(sys.stdin.readline())
        print(json.dumps({"state":"ready","device":"a"*64}),flush=True)
        for line in sys.stdin:
            request=json.loads(line).get("realtime_token")
            if request:
                print(json.dumps({"realtime_token":{"id":request["id"],"route":request["route"],"token":"ephemeral-fixture","expires_at":int(time.time())+60,"model":"fixture","url":"wss://api.openai.com/v1/realtime"}}),flush=True)
        """
        try Data(script.utf8).write(to: helper)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: helper.path)
        let link = ProcessHubLink(executable: helper)
        defer { link.stop() }
        try link.start(key: Data(repeating: 1, count: 32)) { _ in }
        let token = try await link.mintRealtimeToken(route: .openaiRealtime)
        XCTAssertEqual(token.token, "ephemeral-fixture")
        XCTAssertEqual(token.route, .openaiRealtime)
        XCTAssertEqual(token.url, "wss://api.openai.com/v1/realtime")
    }
    func testTokenReceiptRejectsExpiredWrongRouteAndArbitraryEndpoints() async throws {
        let now = Date(timeIntervalSince1970: 1000)
        let good: [String: Any] = ["route": "openai_realtime", "token": "ephemeral", "expires_at": 1100,
            "model": "test", "url": "wss://api.openai.com/v1/realtime?model=test"]
        XCTAssertEqual(try RealtimeTokenReceipt.decode(good, route: .openaiRealtime, now: now).model, "test")
        for (key, value) in [("expires_at", 999 as Any), ("expires_at", true as Any),
            ("route", "gemini_live" as Any), ("url", "wss://attacker.example/audio" as Any),
            ("url", "wss://api.openai.com/v1/realtime?access_token=leak" as Any)] {
            var invalid = good; invalid[key] = value
            XCTAssertThrowsError(try RealtimeTokenReceipt.decode(invalid, route: .openaiRealtime, now: now))
        }
    }
    func testPCMResamplingCarriesPhaseAcrossCallbacks() async {
        var split = RealtimePCMEncoder(rate: 16_000), whole = RealtimePCMEncoder(rate: 16_000)
        let source = (0..<2400).map { Float($0 % 10) / 10 }
        let all = whole.encode(PCMFrame(samples: source, sampleRate: 24_000, timestamp: 0))
        var chunks = Data()
        for index in stride(from: 0, to: source.count, by: 7) {
            chunks += split.encode(PCMFrame(samples: Array(source[index..<min(source.count, index + 7)]), sampleRate: 24_000, timestamp: 0))
        }
        XCTAssertEqual(chunks, all); XCTAssertEqual(all.count, 3200)
        XCTAssertEqual(RealtimePCMEncoder.decode(all).flatMap(\.samples).count, 1600)
    }

    // MARK: Transcription-only mode

    private func readyTranscriptionSession(_ h: SessionSocketHarness) async -> RealtimeVoiceSession {
        let voice = session(h)
        voice.transcriptionOnly = true
        voice.begin(operation: 1); await settle(h)
        h.receive?("{\"type\":\"session.updated\"}")
        return voice
    }
    func testInputTranscriptionDeltasArePublishedForTheCurrentTurn() async {
        let h = SessionSocketHarness()
        let voice = await readyTranscriptionSession(h)
        var partials: [(String, UInt64)] = []
        voice.onPartialTranscript = { partials.append(($0, $1)) }
        h.receive?("{\"type\":\"conversation.item.input_audio_transcription.delta\",\"delta\":\"hello\"}")
        h.receive?("{\"type\":\"conversation.item.input_audio_transcription.delta\",\"delta\":\" bear\"}")
        XCTAssertEqual(partials.map(\.0), ["hello", "hello bear"])
        XCTAssertEqual(partials.map(\.1), [1, 1])
        var finals: [(String, UInt64)] = []
        voice.onFinalTranscript = { finals.append(($0, $1)) }
        h.receive?("{\"type\":\"conversation.item.input_audio_transcription.completed\",\"transcript\":\"hello bear, check my calendar\"}")
        XCTAssertEqual(finals.map(\.0), ["hello bear, check my calendar"])
        XCTAssertEqual(finals.map(\.1), [1])
        voice.close()
    }
    func testTranscriptionOnlyDeliversTranscriptWithoutResponse() async {
        let h = SessionSocketHarness()
        let voice = await readyTranscriptionSession(h)
        var transcripts: [(String, UInt64)] = []
        voice.onTranscript = { transcripts.append(($0, $1)) }
        var finished = 0
        voice.onTurnFinished = { finished += 1 }
        voice.submit(utterance())
        XCTAssertEqual(h.socket.types.filter { $0 == "input_audio_buffer.commit" }.count, 1)
        XCTAssertFalse(h.socket.types.contains("response.create"))
        h.receive?("{\"type\":\"conversation.item.input_audio_transcription.completed\",\"transcript\":\"hello there\"}")
        XCTAssertEqual(transcripts.count, 1)
        XCTAssertEqual(transcripts.first?.0, "hello there")
        XCTAssertEqual(transcripts.first?.1, 1)
        XCTAssertFalse(voice.isTurnActive)
        XCTAssertEqual(finished, 0, "transcription-only turns finish through onTranscript")
        voice.close()
    }
    func testTranscriptionOnlyCommittedTurnFallsBackLocallyWhenSocketDrops() async {
        let h = SessionSocketHarness()
        let voice = await readyTranscriptionSession(h)
        var fallbacks = 0, closed = 0
        voice.onFallback = { _ in fallbacks += 1 }
        voice.onSocketClosed = { closed += 1 }
        voice.submit(utterance())
        h.disconnected?()
        XCTAssertEqual(fallbacks, 1, "a transcript-only commit has no side effects and may retry locally")
        XCTAssertEqual(closed, 1)
        XCTAssertEqual(voice.route, .localMac)
    }
    func testIdleWarmSocketRetiresQuietlyWithoutRouteFallback() async {
        let h = SessionSocketHarness()
        let voice = session(h)
        voice.transcriptionOnly = true
        var closed = 0, routes = 0
        voice.onSocketClosed = { closed += 1 }
        voice.onRoute = { _, _ in routes += 1 }
        voice.warm(); await settle(h)
        h.receive?("{\"type\":\"session.updated\"}")
        XCTAssertTrue(voice.isReady)
        routes = 0
        h.disconnected?()
        XCTAssertEqual(closed, 1)
        XCTAssertEqual(routes, 0, "an idle warm socket closing is not a failover")
        XCTAssertFalse(voice.isReady)
    }
    func testCancelTurnKeepsWarmSocketForShortTapsButRetiresSubmittedTurns() async {
        let h = SessionSocketHarness()
        let voice = await readyTranscriptionSession(h)
        var closed = 0
        voice.onSocketClosed = { closed += 1 }
        voice.cancelTurn()
        XCTAssertFalse(voice.isTurnActive)
        XCTAssertFalse(h.socket.closed, "a short tap that uploaded nothing keeps the warm socket")
        XCTAssertEqual(closed, 0)
        voice.begin(operation: 2)
        voice.submit(utterance(2))
        voice.cancelTurn()
        XCTAssertTrue(h.socket.closed, "a submitted turn is retired")
        XCTAssertEqual(closed, 1)
        XCTAssertFalse(voice.isReady)
    }
    func testMisalignedLivePrefixClearsAndReuploadsAuthoritativeCaptureOnOpenAI() async {
        let h = SessionSocketHarness()
        let voice = await readyTranscriptionSession(h)
        var fallbacks = 0
        voice.onFallback = { _ in fallbacks += 1 }
        var transcripts: [String] = []
        voice.onTranscript = { text, _ in transcripts.append(text) }
        // Live forwarding starts late (e.g. skipped early frames while allowsLiveFrames was false).
        let early = PCMFrame(samples: [Float](repeating: 0.1, count: 480), sampleRate: 24_000, timestamp: 1.0)
        let later = PCMFrame(samples: [Float](repeating: 0.2, count: 480), sampleRate: 24_000, timestamp: 1.02)
        voice.liveFrame(later, operation: 1)
        let clearsBefore = h.socket.types.filter { $0 == "input_audio_buffer.clear" }.count
        voice.submit(Utterance(operationID: 1, frames: [early, later], startedAt: 1.0, endedAt: 1.04))
        XCTAssertEqual(fallbacks, 0, "OpenAI should clear and re-upload instead of falling back locally")
        XCTAssertFalse(h.socket.closed)
        XCTAssertEqual(h.socket.types.filter { $0 == "input_audio_buffer.clear" }.count, clearsBefore + 1)
        XCTAssertEqual(h.socket.types.filter { $0 == "input_audio_buffer.commit" }.count, 1)
        h.receive?("{\"type\":\"conversation.item.input_audio_transcription.completed\",\"transcript\":\"full sentence\"}")
        XCTAssertEqual(transcripts, ["full sentence"])
        voice.close()
    }
}
