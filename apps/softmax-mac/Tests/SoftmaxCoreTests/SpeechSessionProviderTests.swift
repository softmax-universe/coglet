import XCTest
@testable import SoftmaxCore

@MainActor
final class FakeSocket: RealtimeSocket {
    var sent: [[String: Any]] = []
    var closed = false
    var drained = false
    func send(_ text: String) {
        sent.append((try? JSONSerialization.jsonObject(with: Data(text.utf8))) as? [String: Any] ?? [:])
    }
    func close() { closed = true }
    func closeAfterSending() { drained = true; closed = true }
    var types: [String] { sent.compactMap { $0["type"] as? String } }
}

@MainActor
final class FakeMic: WarmEarsMicrophone { var isOpen = false }

struct FakeTokens: RealtimeTokenSource {
    var result: Result<EphemeralRealtimeToken, URLError>
    func mint(route: VoiceRoute) async throws -> EphemeralRealtimeToken { try result.get() }
}

final class Counter: @unchecked Sendable {
    private var n = 0
    private let lock = NSLock()
    func next() -> String { lock.lock(); defer { lock.unlock() }; n += 1; let h = String(n, radix: 16); return String(repeating: "0", count: 32 - h.count) + h }
}

@MainActor
final class SpeechSessionProviderTests: XCTestCase, @unchecked Sendable {
    private func ids() -> NativeIDs { let c = Counter(); return NativeIDs(next: { c.next() }) }
    private func json(_ o: [String: Any]) -> String {
        String(decoding: try! JSONSerialization.data(withJSONObject: o), as: UTF8.self)
    }
    private let session = String(repeating: "e", count: 32)

    // MARK: OpenAI Realtime normalization

    func testOpenAIEventsNormalizeToSpeechEnvelopes() async {
        let socket = FakeSocket()
        let t = OpenAIRealtimeTransport(session: session, ids: ids())
        t.attach(socket, instructions: "be brief", voice: "marin")
        XCTAssertEqual(socket.types, ["session.update"])
        let update = socket.sent[0]["session"] as! [String: Any]
        XCTAssertEqual((update["tools"] as! [[String: Any]]).map { $0["name"] as! String }, ["do", "ask", "remember", "recall"])
        let input = (update["audio"] as! [String: Any])["input"] as! [String: Any]
        XCTAssertTrue(input["turn_detection"] is NSNull, "PTT must disable server VAD")

        let start = t.beginTurn(positionMs: 0)
        guard case .start(let utterance, 0) = start else { return XCTFail("\(start)") }
        t.appendAudio(Data([1, 0, 2, 0]))
        t.commitTurn()
        XCTAssertEqual(Array(socket.types.suffix(3)), ["input_audio_buffer.append", "input_audio_buffer.commit", "response.create"])

        let p1 = t.receive(json(["type": "conversation.item.input_audio_transcription.delta", "delta": "turn on"]))
        let p2 = t.receive(json(["type": "conversation.item.input_audio_transcription.delta", "delta": " lights"]))
        let end = t.receive(json(["type": "conversation.item.input_audio_transcription.completed", "transcript": "turn on lights"]))
        let late = t.receive(json(["type": "conversation.item.input_audio_transcription.delta", "delta": "x"]))
        XCTAssertEqual(p1.events, [.partial(utterance: utterance, revision: 1, text: "turn on")])
        XCTAssertEqual(p2.events, [.partial(utterance: utterance, revision: 2, text: "turn on lights")])
        XCTAssertEqual(end.events, [.end(utterance: utterance, revision: 3, text: "turn on lights", positionMs: 0)])
        XCTAssertEqual(late.events, [], "late partial after end must not reopen")

        let call = t.receive(json(["type": "response.function_call_arguments.done", "call_id": "call_9", "name": "do",
                                   "arguments": json(["app": "home", "request": "lights on"])]))
        guard case .toolCall(let s, let native, "do", let args)? = call.events.first else { return XCTFail("\(call.events)") }
        XCTAssertEqual(s, session); XCTAssertEqual(native.count, 32); XCTAssertNotEqual(native, "call_9")
        XCTAssertEqual(args, ["app": "home", "request": "lights on"])
        let dup = t.receive(json(["type": "response.function_call_arguments.done", "call_id": "call_9", "name": "do",
                                  "arguments": json(["app": "home", "request": "lights on"])]))
        XCTAssertEqual(dup.events, [], "duplicate provider call is not re-delivered")
        let bad = t.receive(json(["type": "response.function_call_arguments.done", "call_id": "c2", "name": "shell",
                                  "arguments": json(["cmd": "rm"])]))
        XCTAssertEqual(bad.events, [], "non-allowlisted tool never reaches the coglet")

        t.toolResult(call: native, output: ["status": "started"], respond: true)
        let item = socket.sent[socket.sent.count - 2]["item"] as! [String: Any]
        XCTAssertEqual(item["call_id"] as? String, "call_9")
        XCTAssertEqual(item["type"] as? String, "function_call_output")
    }

    func testOpenAIBargeInTruncatesAtExactHeardPlayedMs() async {
        let socket = FakeSocket()
        let t = OpenAIRealtimeTransport(session: session, ids: ids())
        t.attach(socket, instructions: "", voice: nil)
        let pcm = Data(count: 48_000).base64EncodedString()  // 1 s received...
        let out = t.receive(json(["type": "response.output_audio.delta", "item_id": "item_A", "delta": pcm]))
        XCTAssertEqual(out.audio?.count, 48_000); XCTAssertEqual(out.providerItem, "item_A")
        t.rendered(frames: 24_000 * 437 / 1000)  // ...but only 437 ms actually rendered
        let event = t.bargeIn(utterance: "1".padding(toLength: 32, withPad: "1", startingAt: 0), stream: "2".padding(toLength: 32, withPad: "2", startingAt: 0))
        guard case .bargeIn(_, _, let item, let played, _, "stopped")? = event else { return XCTFail("\(String(describing: event))") }
        XCTAssertEqual(played, 437)
        XCTAssertEqual(item.count, 32)
        let truncate = socket.sent.last!
        XCTAssertEqual(truncate["type"] as? String, "conversation.item.truncate")
        XCTAssertEqual(truncate["item_id"] as? String, "item_A")
        XCTAssertEqual(truncate["audio_end_ms"] as? Int, 437)
        XCTAssertEqual(socket.types.suffix(2), ["response.cancel", "conversation.item.truncate"])
        XCTAssertNil(t.bargeIn(utterance: "x", stream: "y"), "no barge-in without active output")
        t.close()
        XCTAssertTrue(socket.drained, "close after barge-in must drain the queued truncate before teardown")
    }

    // MARK: Gemini Live normalization

    func testGeminiEventsNormalizeToSpeechEnvelopes() async {
        let socket = FakeSocket()
        let t = GeminiLiveTransport(session: session, ids: ids())
        t.attach(socket, model: "gemini-live-2.5-flash-preview", instructions: "brief")
        let setup = socket.sent[0]["setup"] as! [String: Any]
        XCTAssertEqual(setup["model"] as? String, "models/gemini-live-2.5-flash-preview")
        XCTAssertNil(setup["realtimeInputConfig"], "constrained sessions retain server VAD")
        guard case .start(let utterance, _) = t.beginTurn(positionMs: 5) else { return XCTFail() }
        XCTAssertEqual(socket.sent.count, 1, "begin is local, not explicit activity control")
        t.appendAudio(Data([0, 1])); t.commitTurn()
        XCTAssertEqual((socket.sent.last!["realtimeInput"] as? [String: Any])?["audioStreamEnd"] as? Bool, true)

        let p = t.receive(json(["serverContent": ["inputTranscription": ["text": "what's"]]]))
        let p2 = t.receive(json(["serverContent": ["inputTranscription": ["text": " up"]]]))
        XCTAssertEqual(p.events, [.partial(utterance: utterance, revision: 1, text: "what's")])
        XCTAssertEqual(p2.events, [.partial(utterance: utterance, revision: 2, text: "what's up")])
        let audio = Data(count: 9_600).base64EncodedString()
        let model = t.receive(json(["serverContent": ["modelTurn": ["parts": [["inlineData": ["mimeType": "audio/pcm;rate=24000", "data": audio]]]]]]))
        XCTAssertEqual(model.events, [.end(utterance: utterance, revision: 3, text: "what's up", positionMs: 0)])
        XCTAssertEqual(model.audio?.count, 9_600)

        let call = t.receive(json(["toolCall": ["functionCalls": [["id": "fc1", "name": "remember", "args": ["note": "buy milk"]],
                                                                  ["id": "fc2", "name": "ask", "args": ["question": "q", "extra": "no"]]]]]))
        XCTAssertEqual(call.events.count, 1)
        guard case .toolCall(_, let native, "remember", ["note": "buy milk"]) = call.events[0] else { return XCTFail("\(call.events)") }
        t.toolResult(call: native, output: ["status": "started"])
        let response = ((socket.sent.last!["toolResponse"] as! [String: Any])["functionResponses"] as! [[String: Any]])[0]
        XCTAssertEqual(response["id"] as? String, "fc1")

        t.rendered(frames: 24_000 / 10)
        guard case .bargeIn(_, _, _, 100, _, _)? = t.bargeIn(utterance: utterance, stream: "s") else { return XCTFail() }
        XCTAssertTrue(t.receive(json(["serverContent": ["interrupted": true]])).providerInterrupted)
    }

    func testGeminiScreenFrameSeamRefusesWithoutGrant() async {
        let socket = FakeSocket()
        let t = GeminiLiveTransport(session: session, ids: ids())
        t.attach(socket, model: "m", instructions: "")
        XCTAssertFalse(t.sendScreenFrame(jpeg: Data([0xFF, 0xD8])))
        XCTAssertEqual(socket.sent.count, 1)
        t.screenFramesGranted = true
        XCTAssertTrue(t.sendScreenFrame(jpeg: Data([0xFF, 0xD8])))
    }

    // MARK: WarmEars

    func testWarmEarsNeverOpensMicrophoneAndTearsDown() async {
        let mic = FakeMic()
        var clock = 0.0
        var connects = 0
        var reasons: [WarmEarsController.TeardownReason] = []
        let warm = WarmEarsController(microphone: mic, now: { clock }, connect: { connects += 1 }, disconnect: { reasons.append($0) })
        XCTAssertEqual(warm.ttl, 120)
        warm.userActive(); warm.connected()
        XCTAssertEqual(warm.state, .warm); XCTAssertEqual(connects, 1)
        XCTAssertFalse(mic.isOpen, "pre-warm connects the transport only")
        clock = 119; warm.tick(); XCTAssertEqual(warm.state, .warm)
        warm.userActive(); XCTAssertEqual(connects, 1, "already warm: no reconnect")
        clock = 238; warm.tick(); XCTAssertEqual(warm.state, .warm)
        clock = 239; warm.tick(); XCTAssertEqual(warm.state, .cold); XCTAssertEqual(reasons, [.idle])
        warm.userActive(); warm.connected(); warm.systemWillSleep()
        warm.userActive(); warm.connected(); warm.networkLost()
        XCTAssertEqual(reasons, [.idle, .sleep, .network])
        // In a turn the mic is opened by PushToTalk, and TTL never cuts it.
        warm.userActive(); warm.connected(); warm.turnBegan(); mic.isOpen = true
        clock += 1_000; warm.tick(); XCTAssertEqual(warm.state, .inUse)
        mic.isOpen = false; warm.turnEnded()
        XCTAssertEqual(warm.micOpenDuringPrewarm, 0)
        // A mic open outside a turn while warm is recorded as an invariant violation.
        warm.userActive(); mic.isOpen = true; warm.tick()
        XCTAssertEqual(warm.micOpenDuringPrewarm, 1)
    }

    func testTurnTimingRecorderIsMonotonicAndRedacted() async {
        final class Clock: @unchecked Sendable { var ns: UInt64 = 1_000_000_000 }
        let c = Clock()
        var r = TurnTimingRecorder(clock: { c.ns })
        r.mark(.firstAudio); XCTAssertTrue(r.marks.isEmpty, "nothing before key_down")
        r.mark(.keyDown); c.ns += 30_000_000; r.mark(.captureStart)
        c.ns += 900_000_000; r.mark(.keyUp); c.ns += 400_000_000; r.mark(.firstAudio)
        c.ns += 5_000_000; r.mark(.firstAudio)
        XCTAssertEqual(r.diagnostics, "key_down=0ms capture_start=30ms key_up=930ms first_audio=1330ms")
    }

    // MARK: Route selection / honest fallback

    func testHonestOfflineFallback() async {
        let future = Date().addingTimeInterval(300)
        let ok = EphemeralRealtimeToken(route: .geminiLive, token: "auth_tokens/x", expiresAt: future, model: "m")
        let manager = RealtimeSessionManager(preferred: .geminiLive, tokens: FakeTokens(result: .success(ok)))
        var d = await manager.select()
        XCTAssertEqual(d.route, .geminiLive); XCTAssertEqual(d.token, ok); XCTAssertNil(d.reason)
        XCTAssertTrue(manager.tokenStillUsable())

        manager.networkReachable = false
        d = await manager.select()
        XCTAssertEqual(d.route, .localMac); XCTAssertEqual(d.reason, "offline")

        let failing = RealtimeSessionManager(preferred: .openaiRealtime, tokens: FakeTokens(result: .failure(URLError(.badServerResponse))))
        d = await failing.select()
        XCTAssertEqual(d.route, .localMac, "never silently swaps to the other cloud provider")
        XCTAssertEqual(d.reason, "token_unavailable")
        failing.localSpeechAvailable = false
        d = await failing.select()
        XCTAssertEqual(d.route, .text)

        let mismatched = RealtimeSessionManager(preferred: .openaiRealtime, tokens: FakeTokens(result: .success(ok)))
        d = await mismatched.select()
        XCTAssertEqual(d.route, .localMac); XCTAssertEqual(d.reason, "token_invalid")
    }

    // MARK: Face work routing back into the live session

    func testFaceWorkBridgeAcksOnceAndInjectsReportOnce() async {
        let socket = FakeSocket()
        let t = OpenAIRealtimeTransport(session: session, ids: ids())
        t.attach(socket, instructions: "", voice: nil)
        let call = t.receive(json(["type": "response.function_call_arguments.done", "call_id": "call_1", "name": "ask",
                                   "arguments": json(["question": "weather?"])]))
        guard case .toolCall(_, let native, "ask", _)? = call.events.first else { return XCTFail("\(call.events)") }
        let bridge = FaceWorkBridge(transport: t)

        XCTAssertTrue(bridge.toolResult(call: native, status: "started"))
        XCTAssertFalse(bridge.toolResult(call: native, status: "started"), "one tool_result per call")
        XCTAssertEqual(Array(socket.types.suffix(2)), ["conversation.item.create", "response.create"])
        let output = (socket.sent[socket.sent.count - 2]["item"] as! [String: Any])["output"] as! String
        XCTAssertTrue(output.contains("\"status\":\"started\""), output)

        let before = socket.sent.count
        XCTAssertFalse(bridge.workResult(call: native, status: "succeeded", value: ["summary": "must not answer twice"]))
        XCTAssertEqual(socket.sent.count, before)
        let next = t.receive(json(["type": "response.function_call_arguments.done", "call_id": "call_2", "name": "ask",
                                   "arguments": json(["question": "weather?"])]))
        guard case .toolCall(_, let workCall, _, _)? = next.events.first else { return XCTFail("missing work call") }
        XCTAssertTrue(bridge.workResult(call: workCall, status: "succeeded", value: ["summary": "sunny, 21C"]))
        XCTAssertFalse(bridge.workResult(call: workCall, status: "succeeded", value: ["summary": "again"]))
        XCTAssertEqual(socket.sent.count, before + 2)
        let item = socket.sent[before]["item"] as! [String: Any]
        XCTAssertEqual(item["type"] as? String, "function_call_output")
        XCTAssertEqual(item["call_id"] as? String, "call_2")
        XCTAssertTrue((item["output"] as! String).contains("sunny, 21C"))

        XCTAssertTrue(FaceWorkBridge.spoken(status: "failed", value: ["code": "x", "message": "app closed"]).contains("app closed"))
    }

    // MARK: Transcription-only streaming ASR

    func testOpenAITranscriptionOnlyConfiguresCommitsAndPadsShortTurns() async {
        let socket = FakeSocket()
        let t = OpenAIRealtimeTransport(session: session, ids: ids(), transcriptionOnly: true)
        t.attach(socket, instructions: "ignored", voice: nil, transcriptionModel: "gpt-4o-transcribe")
        let update = socket.sent[0]["session"] as? [String: Any]
        XCTAssertEqual(update?["type"] as? String, "transcription")
        XCTAssertNil(update?["instructions"])
        let input = ((update?["audio"] as? [String: Any])?["input"]) as? [String: Any]
        XCTAssertEqual((input?["transcription"] as? [String: Any])?["model"] as? String, "gpt-4o-transcribe")
        _ = t.beginTurn(positionMs: 0)
        t.appendAudio(Data(count: 1000))
        t.commitTurn()
        XCTAssertEqual(socket.types.suffix(3), ["input_audio_buffer.append", "input_audio_buffer.append", "input_audio_buffer.commit"])
        XCTAssertFalse(socket.types.contains("response.create"))
        let appended = socket.sent.filter { $0["type"] as? String == "input_audio_buffer.append" }
            .compactMap { ($0["audio"] as? String).flatMap { Data(base64Encoded: $0) }?.count }
        XCTAssertEqual(appended.reduce(0, +), 4800, "sub-100 ms turns are padded to the provider minimum")

        let done = t.receive(json(["type": "conversation.item.input_audio_transcription.completed", "transcript": "clear history"]))
        XCTAssertEqual(done.completedTranscript, "clear history")
        XCTAssertFalse(done.outputFinished)
        let failed = t.receive(json(["type": "conversation.item.input_audio_transcription.failed"]))
        XCTAssertTrue(failed.failed)
    }

    func testGeminiTranscriptionOnlyKeepsSubwordDeltasAndFinalizesOnTurnComplete() async {
        let socket = FakeSocket()
        let t = GeminiLiveTransport(session: session, ids: ids(), transcriptionOnly: true)
        t.attach(socket, model: "gemini-transcribe-live-1", instructions: "ignored")
        let setup = socket.sent[0]["setup"] as? [String: Any]
        XCTAssertEqual(setup?["model"] as? String, "models/gemini-transcribe-live-1")
        XCTAssertNotNil(setup?["inputAudioTranscription"])
        _ = t.beginTurn(positionMs: 0)
        XCTAssertEqual(socket.sent.count, 1, "no frames before the first audio upload")
        XCTAssertFalse(t.activityOpen)
        t.appendAudio(Data(count: 640))
        XCTAssertTrue(t.activityOpen)
        XCTAssertNotNil((socket.sent[1]["realtimeInput"] as? [String: Any])?["activityStart"])
        for piece in ["Clear", " hist", "ory"] {
            _ = t.receive(json(["serverContent": ["inputTranscription": ["text": piece]]]))
        }
        let gen = t.receive(json(["serverContent": ["generationComplete": true]]))
        XCTAssertNil(gen.completedTranscript, "generationComplete never finalizes")
        let done = t.receive(json(["serverContent": ["turnComplete": true]]))
        XCTAssertEqual(done.completedTranscript, "Clear history")
        XCTAssertFalse(done.outputFinished)
        t.commitTurn()
        XCTAssertNotNil((socket.sent.last?["realtimeInput"] as? [String: Any])?["activityEnd"])
    }

    func testVoiceLanguageFollowsTheMacAndFallsBackToDetection() {
        for (languages, tag) in [(["en-US", "ar"], "en-US"), (["en"], "en-US"), (["en-IL"], "en-US"), (["en-GB"], "en-GB"),
                                 (["en-Latn-US"], "en-US"), (["fr_CA"], "fr-FR"), (["pt-PT"], "pt-PT")] {
            XCTAssertEqual(VoiceLanguage.preferred(languages)?.tag, tag)
        }
        XCTAssertEqual(VoiceLanguage.preferred(["en-US"])?.code, "en")
        for languages in [[], [""], ["tlh"], ["fil-PH"]] { XCTAssertNil(VoiceLanguage.preferred(languages)) }
    }

    func testTranscriptionNamesTheLanguageForBothProviders() async {
        for (languages, code, tags) in [(["en-US"], "en", ["en-US"]), ([], nil, nil)] as [([String], String?, [String]?)] {
            let language = VoiceLanguage.preferred(languages)
            for transcriptionOnly in [true, false] {
                let socket = FakeSocket()
                OpenAIRealtimeTransport(session: session, ids: ids(), transcriptionOnly: transcriptionOnly)
                    .attach(socket, instructions: "", voice: nil, language: language)
                let update = socket.sent[0]["session"] as? [String: Any]
                let input = (update?["audio"] as? [String: Any])?["input"] as? [String: Any]
                XCTAssertEqual((input?["transcription"] as? [String: Any])?["language"] as? String, code)
                // No prompt or other hint field: project names stay on this Mac.
                XCTAssertEqual(Set((input?["transcription"] as? [String: Any] ?? [:]).keys),
                               code == nil ? ["model"] : ["model", "language"])
            }
            let socket = FakeSocket()
            GeminiLiveTransport(session: session, ids: ids(), transcriptionOnly: true)
                .attach(socket, model: "m", instructions: "", language: language)
            let setup = socket.sent[0]["setup"] as? [String: Any]
            XCTAssertEqual((setup?["inputAudioTranscription"] as? [String: Any])?["languageCodes"] as? [String], tags)
            XCTAssertEqual(Set((setup?["inputAudioTranscription"] as? [String: Any] ?? [:]).keys),
                           tags == nil ? ["mode"] : ["mode", "languageCodes"])
        }
    }

    func testTokenReceiptAcceptsTranscriptionIntentAndGeminiV1beta() async throws {
        let now = Date(timeIntervalSince1970: 1000)
        func receipt(_ url: String, _ route: String) -> [String: Any] {
            ["route": route, "token": "ephemeral", "expires_at": 1100, "model": "m", "url": url]
        }
        XCTAssertNoThrow(try RealtimeTokenReceipt.decode(receipt("wss://api.openai.com/v1/realtime?intent=transcription", "openai_realtime"), route: .openaiRealtime, now: now))
        XCTAssertThrowsError(try RealtimeTokenReceipt.decode(receipt("wss://api.openai.com/v1/realtime?intent=transcription&x=1", "openai_realtime"), route: .openaiRealtime, now: now))
        for version in ["v1alpha", "v1beta"] {
            let url = "wss://generativelanguage.googleapis.com/ws/google.ai.generativelanguage.\(version).GenerativeService.BidiGenerateContentConstrained"
            XCTAssertNoThrow(try RealtimeTokenReceipt.decode(receipt(url, "gemini_live"), route: .geminiLive, now: now))
        }
    }
}
