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
    @MainActor func testStreamingMixedFallbackAndTurnDoneUseOneQueue() {
        let ptt = PushToTalk(keys: ConversationKeys(), audio: ConversationCapture())
        let synth = BridgeTestSynthesis(), device = BridgeTestDevice()
        let player = RuntimeSpeechPlayback(session: FacePlaybackSession(ptt: ptt, speech: FaceSpeechSink(device: device)), synthesis: synth)
        let conversation = HubConversationPlayback(speech: player, driver: LocalFaceDriver())
        var failures = 0; conversation.onFailure = { failures += 1 }
        let frame = PCMFrame(samples: [0.1], sampleRate: 24_000, timestamp: 0)
        conversation.begin("pcm")
        conversation.receive(.audio(turn: "pcm", frames: [frame], chunk: 0, seq: 0, finalAudio: false, final: false))
        XCTAssertEqual(device.scheduled, 1, "plays before EOF")
        device.renderedFrames = 1; device.callbacks[0]()
        conversation.receive(.audio(turn: "pcm", frames: [], chunk: 0, seq: 1, finalAudio: true, final: false))
        conversation.receive(.speech(turn: "pcm", text: "fallback", chunk: 1, final: false))
        conversation.receive(.audio(turn: "pcm", frames: [frame], chunk: 2, seq: 0, finalAudio: true, final: false))
        conversation.receive(.turnDone(turn: "pcm"))
        XCTAssertEqual(synth.completions.count, 1)
        synth.completions[0](.success([frame]))
        device.renderedFrames += 1; device.callbacks[1]()
        XCTAssertEqual(device.scheduled, 3)
        device.renderedFrames += 1; device.callbacks[2]()
        XCTAssertEqual(failures, 0)
        conversation.begin("successor")
        conversation.receive(.speech(turn: "successor", text: "new", chunk: 0, final: true))
        XCTAssertEqual(synth.completions.count, 2)
        conversation.stop()
    }
    @MainActor func testMidChunkStopResetsSequenceAndFinalContinuationClosesStream() {
        let ptt = PushToTalk(keys: ConversationKeys(), audio: ConversationCapture())
        let synth = BridgeTestSynthesis(), device = BridgeTestDevice()
        let player = RuntimeSpeechPlayback(session: FacePlaybackSession(ptt: ptt, speech: FaceSpeechSink(device: device)), synthesis: synth)
        let conversation = HubConversationPlayback(speech: player, driver: LocalFaceDriver())
        var failures = 0; conversation.onFailure = { failures += 1 }
        let frame = PCMFrame(samples: [0.1], sampleRate: 24_000, timestamp: 0)
        conversation.begin("old")
        conversation.receive(.audio(turn: "old", frames: [frame], chunk: 0, seq: 0, finalAudio: false, final: false))
        conversation.stop(); conversation.begin("new")
        conversation.receive(.audio(turn: "new", frames: [frame], chunk: 0, seq: 0, finalAudio: false, final: false))
        conversation.receive(.audio(turn: "new", frames: [], chunk: 0, seq: 1, finalAudio: true, final: true))
        device.renderedFrames = 1; device.callbacks[1]()
        var error: String?
        player.enqueue(text: "independent successor", stream: "third", chunk: 0, final: true) { error = $0 }
        XCTAssertNil(error); XCTAssertEqual(synth.completions.count, 1)
        XCTAssertEqual(failures, 0)
        conversation.stop()
    }
    @MainActor func testTurnDoneAndTextFenceUnclosedAudio() {
        for endWithText in [true, false] {
            let ptt = PushToTalk(keys: ConversationKeys(), audio: ConversationCapture())
            let player = RuntimeSpeechPlayback(session: FacePlaybackSession(ptt: ptt, speech: FaceSpeechSink(device: BridgeTestDevice())), synthesis: BridgeTestSynthesis())
            let conversation = HubConversationPlayback(speech: player, driver: LocalFaceDriver())
            var failures = 0; conversation.onFailure = { failures += 1 }
            conversation.begin("open")
            conversation.receive(.audio(turn: "open", frames: [PCMFrame(samples: [0], sampleRate: 24_000, timestamp: 0)], chunk: 0, seq: 0, finalAudio: false, final: false))
            if endWithText { conversation.receive(.speech(turn: "open", text: "bad", chunk: 1, final: true)) }
            else { conversation.receive(.turnDone(turn: "open")) }
            XCTAssertEqual(failures, 1); XCTAssertNil(conversation.turn)
        }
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
        conversation.receive(.speech(turn: "burst", text: "replay", chunk: 0, final: true))
        XCTAssertEqual(failures, 1); XCTAssertEqual(synth.completions.count, 64)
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
}