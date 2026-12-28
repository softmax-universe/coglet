import XCTest
import FaceMac
@testable import SoftmaxCore

@MainActor private final class ConversationKeys: PushToTalkKeySource {
    var onEvent: ((PushToTalkKeyEvent) -> Void)?
    func start() -> Bool { true }
    func stop() {}
}
@MainActor private final class ConversationCapture: AudioCapture {
    let frames = AsyncStream<PCMFrame> { $0.finish() }
    var inputLevel: Float { 0 }
    func start() throws {}
    func stop() -> [PCMFrame] { [] }
}
final class HubConversationPlaybackTests: XCTestCase {
    @MainActor func testLocalOccupancyRejectsProactiveAndRetiresStaleOutput() {
        let ptt = PushToTalk(keys: ConversationKeys(), audio: ConversationCapture())
        let synth = BridgeTestSynthesis(), device = BridgeTestDevice()
        let player = RuntimeSpeechPlayback(session: FacePlaybackSession(ptt: ptt, speech: FaceSpeechSink(device: device)), synthesis: synth)
        let conversation = HubConversationPlayback(speech: player, driver: LocalFaceDriver())
        var rejected: [String] = [], words: [String] = []
        conversation.onProactiveRejected = { rejected.append($0) }
        conversation.onText = { _, text, _ in words.append(text) }
        conversation.begin("local")
        conversation.receive(.caption(turn: "proactive", text: "not now", chunk: 0))
        XCTAssertEqual(rejected, ["proactive"])
        XCTAssertEqual(conversation.turn, "local")
        conversation.stop()
        conversation.begin("router")
        for event in [HubConversationEvent.caption(turn: "local", text: "old", chunk: 0),
                      .audio(turn: "proactive", chunk: 0, seq: 0, frames: [], finalAudio: true, final: true),
                      .failed(turn: "local"), .turnDone(turn: "local")] {
            conversation.receive(event)
        }
        XCTAssertEqual(conversation.turn, "router")
        XCTAssertTrue(words.isEmpty)
        conversation.receive(.caption(turn: "router", text: "fresh", chunk: 0))
        XCTAssertEqual(words, ["fresh"])
        conversation.stop()
    }

    @MainActor func testFullBurstDrainsOneAtATimeAndCancellationDiscardsBuffer() {
        let ptt = PushToTalk(keys: ConversationKeys(), audio: ConversationCapture())
        let synth = BridgeTestSynthesis(), device = BridgeTestDevice()
        let player = RuntimeSpeechPlayback(session: FacePlaybackSession(ptt: ptt, speech: FaceSpeechSink(device: device)), synthesis: synth)
        let conversation = HubConversationPlayback(speech: player, driver: LocalFaceDriver())
        var failures = 0; conversation.onFailure = { failures += 1 }
        conversation.begin("burst")
        for chunk in 0..<64 { conversation.receive(.speech(turn: "burst", text: "chunk", chunk: UInt64(chunk), final: chunk == 63)) }
        XCTAssertEqual(synth.completions.count, 1); XCTAssertEqual(failures, 0)
        let frame = PCMFrame(samples: [0.1], sampleRate: 16000, timestamp: 0)
        for chunk in 0..<64 {
            XCTAssertEqual(synth.completions.count, chunk + 1)
            synth.completions[chunk](.success([frame]))
            device.renderedFrames = Int64(chunk + 1); device.callbacks[chunk]()
        }
        XCTAssertEqual(device.scheduled, 64); XCTAssertEqual(failures, 0)
        XCTAssertNil(conversation.turn, "a drained final chunk returns the conversation to idle")
        conversation.receive(.speech(turn: "burst", text: "replay", chunk: 0, final: true))
        XCTAssertEqual(failures, 0); XCTAssertEqual(synth.completions.count, 64, "retired turns never replay")
        conversation.begin("cancel")
        for chunk in 0..<64 { conversation.receive(.speech(turn: "cancel", text: "discard", chunk: UInt64(chunk), final: chunk == 63)) }
        conversation.stop(); conversation.begin("replacement")
        synth.completions[64](.success([frame]))
        XCTAssertEqual(device.scheduled, 64); XCTAssertEqual(synth.completions.count, 65)
        conversation.receive(.speech(turn: "cancel", text: "late", chunk: 0, final: true))
        XCTAssertEqual(synth.completions.count, 65)
        conversation.receive(.speech(turn: "replacement", text: "new", chunk: 0, final: true))
        XCTAssertEqual(synth.completions.count, 66)
        conversation.stop()
    }
    /// Wired as the app does: every chunk's playback also reports to the voice session.
    @MainActor func testRouterReplyTimingsSpanTheWholeReply() {
        final class Clock: @unchecked Sendable { var ms: UInt64 = 1000 }
        struct NoTokens: RealtimeTokenSource {
            func mint(route: VoiceRoute) async throws -> EphemeralRealtimeToken { throw HubError.unavailable }
        }
        let clock = Clock()
        let voice = RealtimeVoiceSession(manager: RealtimeSessionManager(preferred: .localMac, tokens: NoTokens()),
                                         timing: TurnTimingRecorder(clock: { clock.ms * 1_000_000 }))
        let ptt = PushToTalk(keys: ConversationKeys(), audio: ConversationCapture())
        let synth = BridgeTestSynthesis(), device = BridgeTestDevice()
        let session = FacePlaybackSession(ptt: ptt, speech: FaceSpeechSink(device: device))
        let player = RuntimeSpeechPlayback(session: session, synthesis: synth)
        let playerResult = session.onResult
        session.onResult = { cancelled in voice.playbackEnded(cancelled: cancelled); playerResult?(cancelled) }
        let conversation = HubConversationPlayback(speech: player, driver: LocalFaceDriver())
        conversation.onMilestone = { turn, milestone in if turn == "one" { voice.mark(milestone) } }
        let frame = PCMFrame(samples: [0.1], sampleRate: 16000, timestamp: 0)
        voice.mark(.keyDown)
        conversation.begin("one")
        clock.ms += 100
        conversation.receive(.speech(turn: "one", text: "first", chunk: 0, final: false))
        conversation.receive(.speech(turn: "one", text: "last", chunk: 1, final: true))
        clock.ms += 100
        synth.completions[0](.success([frame]))
        clock.ms += 100
        device.renderedFrames = 1; device.callbacks[0]()
        XCTAssertNil(voice.timing.marks[.playbackEnd], "one chunk is not the whole reply")
        clock.ms += 100
        synth.completions[1](.success([frame]))
        clock.ms += 100
        device.renderedFrames = 2; device.callbacks[1]()
        XCTAssertEqual(voice.timing.diagnostics, "key_down=0ms first_words=100ms first_audio=200ms playback_end=500ms")

        voice.mark(.keyDown)
        conversation.begin("typed")
        conversation.receive(.speech(turn: "typed", text: "other", chunk: 0, final: true))
        synth.completions[2](.success([frame]))
        device.renderedFrames = 3; device.callbacks[2]()
        XCTAssertEqual(voice.timing.diagnostics, "key_down=0ms", "another turn's speech is not this turn's")
    }
    @MainActor func testCorrelatedChunksPlayAndMoodReachesDriver() throws {
        let ptt = PushToTalk(keys: ConversationKeys(), audio: ConversationCapture())
        let synth = BridgeTestSynthesis(), device = BridgeTestDevice(), driver = LocalFaceDriver()
        let player = RuntimeSpeechPlayback(session: FacePlaybackSession(ptt: ptt, speech: FaceSpeechSink(device: device)), synthesis: synth)
        let conversation = HubConversationPlayback(speech: player, driver: driver)
        conversation.begin("one")
        conversation.receive(.mood(turn: "old", name: "concerned", intensity: 1000, durationMS: 1000))
        XCTAssertEqual(driver.expression, .neutral)
        conversation.receive(.mood(turn: "one", name: "happy", intensity: 800, durationMS: 1000))
        XCTAssertEqual(driver.expression, .happy)
        conversation.receive(.speech(turn: "one", text: "first", chunk: 0, final: false))
        conversation.receive(.speech(turn: "one", text: "last", chunk: 1, final: true))
        XCTAssertEqual(synth.completions.count, 1)
        XCTAssertEqual(driver.expression, .happy, "speech must preserve the turn's mood")
        let frame = PCMFrame(samples: [0.1], sampleRate: 16000, timestamp: 0)
        synth.completions[0](.success([frame]))
        XCTAssertEqual(device.scheduled, 1)
        device.renderedFrames = 1; device.callbacks[0]()
        XCTAssertEqual(synth.completions.count, 2)
        synth.completions[1](.success([frame]))
        device.renderedFrames = 2; device.callbacks[1]()
        XCTAssertEqual(device.scheduled, 2)
        conversation.stop()
        XCTAssertNil(conversation.turn); XCTAssertEqual(driver.expression, .neutral)
    }
    @MainActor func testCancelDisconnectAndReplacementFenceSynthesisAndMood() throws {
        let ptt = PushToTalk(keys: ConversationKeys(), audio: ConversationCapture())
        let synth = BridgeTestSynthesis(), device = BridgeTestDevice(), driver = LocalFaceDriver()
        let player = RuntimeSpeechPlayback(session: FacePlaybackSession(ptt: ptt, speech: FaceSpeechSink(device: device)), synthesis: synth)
        let conversation = HubConversationPlayback(speech: player, driver: driver)
        conversation.begin("old")
        conversation.receive(.speech(turn: "old", text: "delayed", chunk: 0, final: true))
        conversation.stop(); conversation.begin("new")
        synth.completions[0](.success([PCMFrame(samples: [0.1], sampleRate: 16000, timestamp: 0)]))
        conversation.receive(.mood(turn: "old", name: "happy", intensity: 1000, durationMS: 1000))
        conversation.receive(.speech(turn: "old", text: "late", chunk: 1, final: true))
        XCTAssertEqual(device.scheduled, 0); XCTAssertEqual(driver.expression, .neutral)
        var failed = 0; conversation.onFailure = { failed += 1 }
        conversation.receive(.speech(turn: "new", text: "gap", chunk: 1, final: true))
        XCTAssertEqual(failed, 1); XCTAssertNil(conversation.turn)
        conversation.receive(.failed(turn: "new"))
        XCTAssertEqual(failed, 1)
    }
    @MainActor func testProactiveTurnAdoptsWhenIdleAndIsRejectedWhileBusy() throws {
        let ptt = PushToTalk(keys: ConversationKeys(), audio: ConversationCapture())
        let synth = BridgeTestSynthesis(), device = BridgeTestDevice(), driver = LocalFaceDriver()
        let player = RuntimeSpeechPlayback(session: FacePlaybackSession(ptt: ptt, speech: FaceSpeechSink(device: device)), synthesis: synth)
        let conversation = HubConversationPlayback(speech: player, driver: driver)
        var rejected: [String] = [], began = 0, allow = false
        conversation.allowProactive = { allow }
        conversation.onProactiveRejected = { rejected.append($0) }
        conversation.onProactiveBegin = { began += 1 }
        conversation.receive(.mood(turn: "p1", name: "happy", intensity: 500, durationMS: 500))
        XCTAssertEqual(rejected, ["p1"]); XCTAssertNil(conversation.turn); XCTAssertEqual(began, 0)
        allow = true
        conversation.receive(.mood(turn: "p1", name: "happy", intensity: 500, durationMS: 500))
        XCTAssertNil(conversation.turn, "a retired turn id is never re-adopted")
        conversation.receive(.mood(turn: "p2", name: "happy", intensity: 500, durationMS: 500))
        XCTAssertEqual(conversation.turn, "p2"); XCTAssertEqual(began, 1)
        // Mood-only proactive turn: TurnDone closes it immediately.
        conversation.receive(.turnDone(turn: "p2"))
        XCTAssertNil(conversation.turn)
        // A turn still draining audio rejects another proactive opener.
        conversation.begin("user")
        conversation.receive(.speech(turn: "user", text: "hi", chunk: 0, final: true))
        conversation.receive(.mood(turn: "p3", name: "happy", intensity: 500, durationMS: 500))
        XCTAssertEqual(rejected, ["p1", "p3"]); XCTAssertEqual(conversation.turn, "user")
        conversation.stop()
    }

    @MainActor func testReportsEveryTurnChangeOnce() {
        let ptt = PushToTalk(keys: ConversationKeys(), audio: ConversationCapture())
        let player = RuntimeSpeechPlayback(session: FacePlaybackSession(ptt: ptt, speech: FaceSpeechSink(device: BridgeTestDevice())), synthesis: BridgeTestSynthesis())
        let conversation = HubConversationPlayback(speech: player, driver: LocalFaceDriver())
        var turns: [String?] = []
        conversation.onTurnChanged = { [unowned conversation] in turns.append(conversation.turn) }
        conversation.begin("a")
        conversation.begin("b")
        conversation.receive(.turnDone(turn: "b"))
        conversation.stop()
        XCTAssertEqual(turns, ["a", nil, "b", nil])
    }

    @MainActor private func fixture() -> (HubConversationPlayback, BridgeTestSynthesis, BridgeTestDevice) {
        let ptt = PushToTalk(keys: ConversationKeys(), audio: ConversationCapture())
        let synth = BridgeTestSynthesis(), device = BridgeTestDevice()
        let player = RuntimeSpeechPlayback(session: FacePlaybackSession(ptt: ptt, speech: FaceSpeechSink(device: device)), synthesis: synth)
        return (HubConversationPlayback(speech: player, driver: LocalFaceDriver()), synth, device)
    }
    private let frame = PCMFrame(samples: [0.1], sampleRate: 24000, timestamp: 0)

    @MainActor func testSilentTurnDeliversWordsWithoutSoundAndRetiresAtItsFinalChunk() {
        let (conversation, synth, device) = fixture()
        var words: [String] = [], audioOnly = 0, failures = 0, speaks = false
        conversation.speaks = { speaks }
        conversation.onText = { words.append("\($0)/\($2)/\($1)") }
        conversation.onAudioOnly = { _ in audioOnly += 1 }
        conversation.onFailure = { failures += 1 }
        conversation.begin("text")
        conversation.receive(.speech(turn: "text", text: "one", chunk: 0, final: false))
        speaks = true // a turn that began silent stays silent
        conversation.receive(.speech(turn: "text", text: "two", chunk: 1, final: true))
        XCTAssertNil(conversation.turn)
        speaks = false
        // Captioned audio already on the wire when the person turned voice off.
        conversation.receive(.caption(turn: "proactive", text: "hello", chunk: 0))
        XCTAssertEqual(conversation.turn, "proactive")
        conversation.receive(.audio(turn: "proactive", chunk: 0, seq: 0, frames: [frame], finalAudio: false, final: false))
        conversation.receive(.audio(turn: "proactive", chunk: 0, seq: 1, frames: [], finalAudio: true, final: true))
        XCTAssertNil(conversation.turn)
        XCTAssertEqual(words, ["text/0/one", "text/1/two", "proactive/0/hello"])
        XCTAssertEqual(audioOnly, 0)
        // Conversation v4 and older send no words with their audio.
        conversation.receive(.audio(turn: "old", chunk: 0, seq: 0, frames: [frame], finalAudio: true, final: false))
        conversation.receive(.turnDone(turn: "old"))
        XCTAssertNil(conversation.turn); XCTAssertEqual(audioOnly, 1)
        XCTAssertEqual(synth.completions.count, 0); XCTAssertEqual(device.scheduled, 0); XCTAssertEqual(failures, 0)
        // Silence does not relax chunk validation.
        conversation.begin("gap")
        conversation.receive(.speech(turn: "gap", text: "late", chunk: 1, final: true))
        XCTAssertEqual(failures, 1); XCTAssertNil(conversation.turn)
    }

    @MainActor func testTurningVoiceOffMidReplyStopsSoundAndKeepsReceivingWords() {
        let (conversation, _, device) = fixture()
        var words: [String] = [], failures = 0, audioOnly: [String] = []
        conversation.onText = { _, text, _ in words.append(text) }
        conversation.onAudioOnly = { audioOnly.append($0) }
        conversation.onFailure = { failures += 1 }
        conversation.begin("a")
        conversation.receive(.caption(turn: "a", text: "one", chunk: 0))
        conversation.receive(.audio(turn: "a", chunk: 0, seq: 0, frames: [frame], finalAudio: false, final: false))
        XCTAssertEqual(device.scheduled, 1)
        conversation.silenceCurrentTurn()
        XCTAssertEqual(conversation.turn, "a"); XCTAssertEqual(failures, 0)
        conversation.receive(.audio(turn: "a", chunk: 0, seq: 1, frames: [frame], finalAudio: true, final: false))
        conversation.receive(.speech(turn: "a", text: "two", chunk: 1, final: true))
        XCTAssertNil(conversation.turn); XCTAssertEqual(device.scheduled, 1); XCTAssertEqual(failures, 0)
        XCTAssertEqual(words, ["one", "two"]); XCTAssertEqual(audioOnly, [])
        // Fully received but still playing: nothing else will arrive, so the turn ends here.
        conversation.begin("b")
        conversation.receive(.audio(turn: "b", chunk: 0, seq: 0, frames: [frame], finalAudio: true, final: true))
        XCTAssertEqual(conversation.turn, "b")
        conversation.silenceCurrentTurn()
        XCTAssertNil(conversation.turn); XCTAssertEqual(failures, 0)
        XCTAssertEqual(audioOnly, ["b"], "no words came with this audio, so say so")
    }

    @MainActor func testSpokenTurnReportsWordsAndPlaysNormally() {
        let (conversation, synth, _) = fixture()
        var words: [String] = []
        conversation.onText = { _, text, _ in words.append(text) }
        conversation.begin("a")
        conversation.receive(.speech(turn: "a", text: "hi", chunk: 0, final: true))
        XCTAssertEqual(words, ["hi"]); XCTAssertEqual(synth.completions.count, 1); XCTAssertEqual(conversation.turn, "a")
        conversation.stop()
    }
}
