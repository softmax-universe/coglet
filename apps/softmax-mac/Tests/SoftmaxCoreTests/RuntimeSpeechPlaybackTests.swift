import XCTest
import FaceMac
@testable import SoftmaxCore

@MainActor final class BridgeTestSynthesis: LocalSpeechSynthesis {
    var completions: [@MainActor (Result<[PCMFrame], Error>) -> Void] = []
    var cancels = 0
    func synthesize(_ text: String, completion: @escaping @MainActor (Result<[PCMFrame], Error>) -> Void) -> (@MainActor () -> Void) {
        completions.append(completion)
        return { self.cancels += 1 }
    }
}
@MainActor final class BridgeTestDevice: FacePlaybackDevice {
    var renderedFrames: Int64 = 0
    var callbacks: [@MainActor () -> Void] = []
    var scheduled = 0
    var stopped = 0
    func schedule(_ frame: PCMFrame, completion: @escaping @MainActor () -> Void) throws {
        scheduled += 1; callbacks.append(completion)
    }
    var flushed = 0
    func stop() { stopped += 1; renderedFrames = 0 }
    func flush() { flushed += 1; renderedFrames = 0 }
}
@MainActor private final class BridgeKeys: PushToTalkKeySource {
    var onEvent: ((PushToTalkKeyEvent) -> Void)?
    func start() -> Bool { true }
    func stop() {}
}
@MainActor private final class BridgeCapture: AudioCapture {
    let frames = AsyncStream<PCMFrame> { $0.finish() }
    var inputLevel: Float { 0 }
    func start() throws {}
    func stop() -> [PCMFrame] { [] }
}
final class RuntimeSpeechPlaybackTests: XCTestCase {
    @MainActor private func historyFixture(now: @escaping () -> UInt64 = { 10 })
        -> (RuntimeSpeechPlayback, BridgeTestSynthesis, BridgeTestDevice) {
        let ptt = PushToTalk(keys: BridgeKeys(), audio: BridgeCapture())
        let synth = BridgeTestSynthesis(); let device = BridgeTestDevice()
        let player = RuntimeSpeechPlayback(
            session: FacePlaybackSession(ptt: ptt, speech: FaceSpeechSink(device: device)),
            synthesis: synth, now: now)
        return (player, synth, device)
    }
    @MainActor private func admit(_ player: RuntimeSpeechPlayback, audio: Bool, stream: String,
                                 chunk: UInt64 = 0, final: Bool = true,
                                 completion: @escaping (String?) -> Void) {
        if audio {
            player.enqueueAudio(stream: stream, chunk: chunk, seq: 0,
                                frames: [PCMFrame(samples: [0.1], sampleRate: 16000, timestamp: 0)],
                                finalAudio: true, final: final, completion: completion)
        } else {
            player.enqueue(text: "chunk", stream: stream, chunk: chunk, final: final, completion: completion)
        }
    }
    @MainActor private func render(_ synth: BridgeTestSynthesis, _ device: BridgeTestDevice, audio: Bool) {
        if !audio {
            guard !synth.completions.isEmpty else { XCTFail("missing synthesis"); return }
            synth.completions.removeFirst()(.success([
                PCMFrame(samples: [0.1], sampleRate: 16000, timestamp: 0)
            ]))
        }
        guard !device.callbacks.isEmpty else { XCTFail("missing native playback"); return }
        device.callbacks.removeFirst()()
    }
    @MainActor func testCompletedHistoryDoesNotExhaustEitherAdmissionPath() {
        for audio in [false, true] {
            let (player, synth, device) = historyFixture()
            var completed = 0
            for index in 0..<4100 {
                admit(player, audio: audio, stream: "done-\(index)") {
                    XCTAssertNil($0); completed += 1
                }
                render(synth, device, audio: audio)
            }
            XCTAssertEqual(completed, 4100)
            // Even the oldest ID must remain fenced after >4096 later replies.
            for chunk in [UInt64(0), 1] {
                admit(player, audio: audio, stream: "done-0", chunk: chunk) { XCTAssertEqual($0, "conflict") }
            }
            admit(player, audio: audio, stream: "after-history") { XCTAssertNil($0); completed += 1 }
            render(synth, device, audio: audio)
            XCTAssertEqual(completed, 4101)
            player.stop()
        }
    }
    @MainActor func testCancelledAndClosedHistoriesDoNotExhaustEitherAdmissionPath() {
        for audio in [false, true] {
            for close in [false, true] {
                let (player, synth, device) = historyFixture()
                var completed = 0
                for index in 0..<4100 {
                    let stream = "retired-\(index)"
                    admit(player, audio: audio, stream: stream, final: false) {
                        XCTAssertEqual($0, close ? nil : "cancelled"); completed += 1
                    }
                    if close {
                        // Alternate closing a queued/native item and an already drained gap.
                        if index.isMultiple(of: 2) { player.closeStream(stream) }
                        render(synth, device, audio: audio)
                        player.closeStream(stream)
                    } else {
                        player.stop()
                        // Deliver stale native/synthesis callbacks after retirement.
                        for callback in synth.completions { callback(.success([])) }
                        synth.completions.removeAll()
                        for callback in device.callbacks { callback() }
                        device.callbacks.removeAll()
                    }
                }
                XCTAssertEqual(completed, 4100)
                for chunk in [UInt64(0), 1] {
                    admit(player, audio: audio, stream: "retired-0", chunk: chunk) { XCTAssertEqual($0, "conflict") }
                    admit(player, audio: audio, stream: "retired-4099", chunk: chunk) { XCTAssertEqual($0, "conflict") }
                }
                player.enqueueAudio(stream: "retired-4099", chunk: 0, seq: 1, frames: [],
                                    finalAudio: true, final: true) { XCTAssertEqual($0, "conflict") }
                admit(player, audio: audio, stream: "after-retirement") { XCTAssertNil($0); completed += 1 }
                render(synth, device, audio: audio)
                XCTAssertEqual(completed, 4101)
                player.stop()
            }
        }
    }
    @MainActor func testRetirementWindowIncludesDeadlineHoldAndDoesNotEvictLiveQueuedChunks() {
        for audio in [false, true] {
            var clock: UInt64 = 10
            let (player, synth, device) = historyFixture(now: { clock })
            admit(player, audio: audio, stream: "old") { XCTAssertNil($0) }
            render(synth, device, audio: audio)
            clock += 24 * 60 * 60 * 1_000_000
            admit(player, audio: audio, stream: "old") { XCTAssertEqual($0, "conflict") }
            // Keep both current and queued chunks live across history expiry.
            var liveCompleted = 0
            admit(player, audio: audio, stream: "live", final: false) { XCTAssertNil($0); liveCompleted += 1 }
            admit(player, audio: audio, stream: "live", chunk: 1, final: false) { XCTAssertNil($0); liveCompleted += 1 }
            clock += 61 * 1_000_000
            admit(player, audio: audio, stream: "old") { XCTAssertEqual($0, "conflict") }
            admit(player, audio: audio, stream: "live", chunk: 0) { XCTAssertEqual($0, "conflict") }
            render(synth, device, audio: audio)
            render(synth, device, audio: audio)
            admit(player, audio: audio, stream: "live", chunk: 2) { XCTAssertNil($0); liveCompleted += 1 }
            render(synth, device, audio: audio)
            XCTAssertEqual(liveCompleted, 3)
            // History expired, but a delayed nonzero chunk still cannot open a stream.
            admit(player, audio: audio, stream: "old", chunk: 1) { XCTAssertEqual($0, "conflict") }
            admit(player, audio: audio, stream: "old") { XCTAssertNil($0) }
            render(synth, device, audio: audio)
            // Retirement of live happened only now, not at its final admission.
            admit(player, audio: audio, stream: "live") { XCTAssertEqual($0, "conflict") }
            player.stop()
        }
    }

    @MainActor func testQueuedFinalRemainsProtectedUntilItActuallyDrains() {
        for audio in [false, true] {
            var clock: UInt64 = 10
            let (player, synth, device) = historyFixture(now: { clock })
            var completed = 0
            admit(player, audio: audio, stream: "held", final: false) { XCTAssertNil($0); completed += 1 }
            admit(player, audio: audio, stream: "held", chunk: 1) { XCTAssertNil($0); completed += 1 }
            clock += 25 * 60 * 60 * 1_000_000
            admit(player, audio: audio, stream: "other") { XCTAssertEqual($0, "conflict") }
            admit(player, audio: audio, stream: "held") { XCTAssertEqual($0, "conflict") }
            render(synth, device, audio: audio)
            render(synth, device, audio: audio)
            XCTAssertEqual(completed, 2)
            admit(player, audio: audio, stream: "held") { XCTAssertEqual($0, "conflict") }
            admit(player, audio: audio, stream: "other") { XCTAssertNil($0); completed += 1 }
            render(synth, device, audio: audio)
            XCTAssertEqual(completed, 3)
            player.stop()
        }
    }
    @MainActor func testFinalAudioContinuationRetiresOnlyAfterNativeDrain() {
        let (player, synth, device) = historyFixture()
        let frame = PCMFrame(samples: [0.1], sampleRate: 16000, timestamp: 0)
        var completed = false
        player.enqueueAudio(stream: "pcm", chunk: 0, seq: 0, frames: [frame],
                            finalAudio: false, final: false) { XCTAssertNil($0); completed = true }
        device.callbacks.removeFirst()()
        XCTAssertFalse(completed)
        player.enqueueAudio(stream: "pcm", chunk: 0, seq: 1, frames: [frame],
                            finalAudio: true, final: true) { XCTAssertNil($0) }
        XCTAssertFalse(completed)
        render(synth, device, audio: true)
        XCTAssertTrue(completed)
        player.enqueueAudio(stream: "pcm", chunk: 0, seq: 2, frames: [],
                            finalAudio: true, final: true) { XCTAssertEqual($0, "conflict") }
        admit(player, audio: true, stream: "pcm") { XCTAssertEqual($0, "conflict") }
        player.stop()
    }
    @MainActor func testNewCaptureInStreamGapFencesDelayedChunk() throws {
        let keys = BridgeKeys(); let ptt = PushToTalk(keys: keys, audio: BridgeCapture())
        ptt.permissions = .init(microphone: .granted, inputMonitoring: .granted); ptt.start()
        let synth = BridgeTestSynthesis(); let device = BridgeTestDevice()
        let player = RuntimeSpeechPlayback(session: FacePlaybackSession(ptt: ptt, speech: FaceSpeechSink(device: device)), synthesis: synth)
        ptt.stopPlayback = { player.stop() }
        player.enqueue(text: "first", stream: "gap", chunk: 0, final: false) { _ in }
        let frame = PCMFrame(samples: [0.1], sampleRate: 16000, timestamp: 0)
        synth.completions[0](.success([frame]))
        device.renderedFrames = 1; device.callbacks[0]()
        XCTAssertEqual(ptt.state, .idle)
        keys.onEvent?(.press)
        XCTAssertEqual(ptt.state, .listening)
        var delayedResult: String?
        player.enqueue(text: "old continuation", stream: "gap", chunk: 1, final: true) { delayedResult = $0 }
        XCTAssertEqual(ptt.state, .listening, "old output must not cancel new capture")
        XCTAssertEqual(synth.completions.count, 1, "old stream must not synthesize after a new press")
        XCTAssertEqual(delayedResult, "conflict")
        player.stop(); ptt.shutdown()
    }
    @MainActor func testOutputStaysReadyBetweenChunksAndStopsBeforeTheMicrophoneOpens() {
        let keys = BridgeKeys(); let ptt = PushToTalk(keys: keys, audio: BridgeCapture())
        ptt.permissions = .init(microphone: .granted, inputMonitoring: .granted); ptt.start()
        let synth = BridgeTestSynthesis(); let device = BridgeTestDevice()
        // The app's own wrapper must pass both kinds of stop through.
        let sink = FaceSpeechSink(device: ObservedFacePlayback(device: device))
        let player = RuntimeSpeechPlayback(session: FacePlaybackSession(ptt: ptt, speech: sink), synthesis: synth)
        ptt.stopPlayback = { player.stop() }
        let frame = PCMFrame(samples: [0.1], sampleRate: 16000, timestamp: 0)
        for chunk in 0..<2 {
            player.enqueue(text: "sentence", stream: "s", chunk: UInt64(chunk), final: chunk == 1) { _ in }
            synth.completions[chunk](.success([frame])); device.callbacks[chunk]()
        }
        XCTAssertEqual(device.scheduled, 2)
        XCTAssertGreaterThan(device.flushed, 0)
        XCTAssertEqual(device.stopped, 0)
        ptt.willStartCapture = { XCTAssertEqual(device.stopped, 1) }
        keys.onEvent?(.press)
        XCTAssertEqual(ptt.state, .listening); XCTAssertEqual(device.stopped, 1)
        ptt.shutdown()
    }
    @MainActor func testExpiredSynthesisCannotStartNativePlayback() throws {
        let ptt = PushToTalk(keys: BridgeKeys(), audio: BridgeCapture())
        let synth = BridgeTestSynthesis(); let device = BridgeTestDevice()
        var clock: UInt64 = 10
        let player = RuntimeSpeechPlayback(session: FacePlaybackSession(ptt: ptt, speech: FaceSpeechSink(device: device)), synthesis: synth, now: { clock })
        var result: String?
        player.enqueue(text: "late", stream: "late", chunk: 0, final: true, deadline: 20) { result = $0 }
        clock = 20
        synth.completions[0](.success([PCMFrame(samples: [0.1], sampleRate: 16000, timestamp: 0)]))
        XCTAssertEqual(result, "deadline_exceeded")
        XCTAssertEqual(device.scheduled, 0)
    }
    @MainActor func testSynthesisIsNotSuccessAndBargeFencesOldNativeCompletion() throws {
        let keys = BridgeKeys(); let ptt = PushToTalk(keys: keys, audio: BridgeCapture())
        ptt.permissions = .init(microphone: .granted, inputMonitoring: .granted); ptt.start()
        let device = BridgeTestDevice(); let synth = BridgeTestSynthesis()
        let sink = FaceSpeechSink(device: device)
        let player = RuntimeSpeechPlayback(session: FacePlaybackSession(ptt: ptt, speech: sink), synthesis: synth)
        ptt.stopPlayback = { player.stop() }
        var outcomes: [String?] = []
        let frame = PCMFrame(samples: [0.1], sampleRate: 16000, timestamp: 0)
        player.enqueue(text: "hello", stream: "one", chunk: 0, final: true) { outcomes.append($0) }
        XCTAssertEqual(ptt.state, .speaking)
        synth.completions[0](.success([frame]))
        XCTAssertEqual(device.scheduled, 1)
        XCTAssertTrue(outcomes.isEmpty, "synthesis/scheduling is not playback")
        let old = device.callbacks[0]
        keys.onEvent?(.press)
        XCTAssertEqual(outcomes, ["cancelled"])
        XCTAssertEqual(ptt.state, .listening)
        XCTAssertFalse(sink.active)
        old(); synth.completions[0](.success([frame]))
        XCTAssertEqual(device.scheduled, 1)
        XCTAssertEqual(outcomes.count, 1)
        ptt.cancel()
        player.enqueue(text: "new", stream: "two", chunk: 0, final: true) { outcomes.append($0) }
        synth.completions[1](.success([frame]))
        old()
        XCTAssertEqual(ptt.state, .speaking)
        device.renderedFrames = 1; device.callbacks[1]()
        XCTAssertEqual(outcomes.count, 2)
        XCTAssertNil(outcomes.last!)
        XCTAssertEqual(ptt.state, .idle)
        player.stop(); ptt.shutdown()
    }
    @MainActor func testStreamOrderingCapacityAndFailureCancelSuccessors() throws {
        let ptt = PushToTalk(keys: BridgeKeys(), audio: BridgeCapture())
        let synth = BridgeTestSynthesis(); let device = BridgeTestDevice()
        let player = RuntimeSpeechPlayback(session: FacePlaybackSession(ptt: ptt, speech: FaceSpeechSink(device: device)), synthesis: synth)
        var results: [String?] = []
        player.enqueue(text: "gap", stream: "a", chunk: 1, final: false) { results.append($0) }
        XCTAssertEqual(results, ["conflict"])
        results = []
        for chunk in 0..<64 { player.enqueue(text: "chunk", stream: "a", chunk: UInt64(chunk), final: false) { results.append($0) } }
        XCTAssertEqual(synth.completions.count, 1)
        player.enqueue(text: "full", stream: "a", chunk: 64, final: false) { results.append($0) }
        XCTAssertEqual(results, ["resource_exhausted"])
        synth.completions[0](.failure(LocalSpeechSynthesisError.unavailable))
        XCTAssertEqual(results.count, 65)
        XCTAssertEqual(results[1], "unavailable")
        XCTAssertEqual(results.dropFirst(2).compactMap { $0 }, Array(repeating: "cancelled", count: 63))
        player.enqueue(text: "reuse", stream: "a", chunk: 64, final: true) { results.append($0) }
        XCTAssertEqual(results.last!, "conflict")
    }
    @MainActor func testNativeQueueBackpressureRetainsUnscheduledPCM() async throws {
        let ptt = PushToTalk(keys: BridgeKeys(), audio: BridgeCapture())
        let synth = BridgeTestSynthesis(); let device = BridgeTestDevice()
        let player = RuntimeSpeechPlayback(session: FacePlaybackSession(ptt: ptt, speech: FaceSpeechSink(device: device)), synthesis: synth)
        let second = PCMFrame(samples: Array(repeating: 0.1, count: 8000), sampleRate: 8000, timestamp: 0)
        var finished = false
        player.enqueue(text: "long", stream: "a", chunk: 0, final: true) { _ in finished = true }
        synth.completions[0](.success(Array(repeating: second, count: 12)))
        XCTAssertEqual(device.scheduled, 10)
        XCTAssertFalse(finished)
        device.renderedFrames = 16000
        for _ in 0..<20 where device.scheduled < 12 { try await Task.sleep(for: .milliseconds(20)) }
        XCTAssertEqual(device.scheduled, 12)
        XCTAssertFalse(finished)
        player.stop()
        XCTAssertTrue(finished)
    }
}
