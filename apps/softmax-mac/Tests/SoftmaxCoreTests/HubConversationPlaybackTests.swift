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
}
