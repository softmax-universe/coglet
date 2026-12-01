import XCTest
import FaceMac
#if canImport(FoundationNetworking)
import FoundationNetworking
#endif
@testable import SoftmaxCore

@MainActor private final class SessionSocketHarness {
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
        var fallbacks = 0
        voice.onFallback = { _ in fallbacks += 1 }
        voice.begin(operation: 1); await settle(h)
        h.receive?("{\"type\":\"session.updated\"}"); voice.submit(utterance())
        h.disconnected?()
        XCTAssertEqual(fallbacks, 0, "submitted cloud work may already have effects")
        XCTAssertEqual(voice.route, .localMac)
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
}
