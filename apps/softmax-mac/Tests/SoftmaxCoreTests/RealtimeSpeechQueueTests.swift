import XCTest
import FaceMac
#if canImport(FoundationNetworking)
import FoundationNetworking
#endif
@testable import SoftmaxCore

@MainActor private final class RealtimeQueueDevice: FacePlaybackDevice {
    var renderedFrames: Int64 = 0
    var onOutputChange: (@MainActor () -> Void)?
    var scheduled: [PCMFrame] = []
    var waiting: [(Int, @MainActor () -> Void)] = []
    var fail = false
    func schedule(_ frame: PCMFrame, completion: @escaping @MainActor () -> Void) throws {
        if fail { throw FacePlaybackError.invalidPCM }
        scheduled.append(frame); waiting.append((frame.samples.count, completion))
    }
    func render() {
        let next = waiting.removeFirst()
        renderedFrames += Int64(next.0); next.1()
    }
    func stop() { renderedFrames = 0; waiting.removeAll() }
    func flush() { stop() }
}

final class RealtimeSpeechQueueTests: XCTestCase {
    private func pcm(_ index: Int, count: Int = 24000) -> PCMFrame {
        PCMFrame(samples: Array(repeating: Float(index) / 100, count: count), sampleRate: 24000, timestamp: 0)
    }
    @MainActor func testTwentyFiveSecondsSchedulesEverySampleInOrderAndFinishesAfterTail() throws {
        let device = RealtimeQueueDevice(); let sink = FaceSpeechSink(device: device)
        let queue = RealtimeSpeechQueue(speech: sink, begin: { sink.begin() })
        var results: [Bool] = []
        sink.onFinish = { results.append($0); _ = queue.playbackEnded(cancelled: $0) }
        let reply = (0..<25).map { pcm($0) }
        try queue.enqueue(reply)
        XCTAssertEqual(device.scheduled.count, 10)
        XCTAssertEqual(queue.pendingCount, 15)
        try queue.finish()
        XCTAssertTrue(results.isEmpty)
        for _ in 0..<25 {
            device.render(); try queue.drain()
        }
        XCTAssertEqual(device.scheduled.flatMap(\.samples), reply.flatMap(\.samples))
        XCTAssertEqual(results, [false]); XCTAssertFalse(sink.active)
    }
    @MainActor func testExactCapacityAndOneFrameBeyond() throws {
        let device = RealtimeQueueDevice(); let sink = FaceSpeechSink(device: device)
        let queue = RealtimeSpeechQueue(speech: sink, begin: { sink.begin() })
        try queue.enqueue((0..<10).map { pcm($0) })
        XCTAssertEqual(device.scheduled.count, 10); XCTAssertEqual(queue.pendingCount, 0)
        try queue.enqueue([pcm(10, count: 1)])
        XCTAssertEqual(device.scheduled.count, 10); XCTAssertEqual(queue.pendingCount, 1)
        device.render(); try queue.drain()
        XCTAssertEqual(device.scheduled.last?.samples, [0.1])
        queue.cancel()
    }
    @MainActor func testEnvelopeCapacityRetriesWithoutChangingSinkLimits() throws {
        let device = RealtimeQueueDevice(); let sink = FaceSpeechSink(device: device)
        let queue = RealtimeSpeechQueue(speech: sink, begin: { sink.begin() })
        try queue.enqueue(Array(repeating: pcm(1, count: 1), count: 513))
        XCTAssertEqual(device.scheduled.count, 512); XCTAssertEqual(queue.pendingCount, 1)
        device.render(); try queue.drain()
        XCTAssertEqual(device.scheduled.count, 513)
        queue.cancel()
    }
    @MainActor func testPendingCapOverflowIsTerminalAndFreshReplyWorks() throws {
        let device = RealtimeQueueDevice(); let sink = FaceSpeechSink(device: device)
        let queue = RealtimeSpeechQueue(speech: sink, begin: { sink.begin() })
        try queue.enqueue(Array(repeating: pcm(1), count: 40))
        XCTAssertEqual(queue.pendingCount, 30)
        XCTAssertThrowsError(try queue.enqueue([pcm(1, count: 1)]))
        XCTAssertFalse(queue.active); XCTAssertFalse(sink.active); XCTAssertEqual(queue.pendingCount, 0)
        try queue.enqueue([pcm(2)]); XCTAssertTrue(sink.active)
        queue.cancel()
    }
    @MainActor func testCancellationFencesQueuedTailAndOldCompletion() throws {
        let device = RealtimeQueueDevice(); let sink = FaceSpeechSink(device: device)
        let queue = RealtimeSpeechQueue(speech: sink, begin: { sink.begin() })
        try queue.enqueue(Array(repeating: pcm(1), count: 25)); try queue.finish()
        let stale = device.waiting[0].1
        queue.cancel(); stale(); try queue.drain()
        XCTAssertEqual(device.scheduled.count, 10); XCTAssertEqual(queue.pendingCount, 0)
        device.onOutputChange?(); try queue.drain()
        XCTAssertEqual(device.scheduled.count, 10)
        try queue.enqueue([pcm(2)]); try queue.finish()
        device.render(); XCTAssertFalse(sink.active)
    }
    @MainActor func testOutputChangeContinuesPendingTailAfterProviderEnd() throws {
        let device = RealtimeQueueDevice(); let sink = FaceSpeechSink(device: device)
        let queue = RealtimeSpeechQueue(speech: sink, begin: { sink.begin() })
        var terminal: [Bool] = []
        sink.onFinish = { if queue.playbackEnded(cancelled: $0) { terminal.append($0) } }
        try queue.enqueue((0..<25).map { pcm($0) }); try queue.finish()
        device.onOutputChange?()
        XCTAssertTrue(terminal.isEmpty)
        try queue.drain()
        for _ in 0..<15 { device.render(); try queue.drain() }
        XCTAssertEqual(device.scheduled.count, 25)
        XCTAssertEqual(terminal, [false])
    }
    @MainActor func testInvalidPCMAndDeviceErrorAreNotRetried() throws {
        let device = RealtimeQueueDevice(); let sink = FaceSpeechSink(device: device)
        let queue = RealtimeSpeechQueue(speech: sink, begin: { sink.begin() })
        XCTAssertThrowsError(try queue.enqueue([PCMFrame(samples: [.nan], sampleRate: 24000, timestamp: 0)]))
        device.fail = true
        XCTAssertThrowsError(try queue.enqueue([pcm(1)]))
        XCTAssertFalse(queue.active); XCTAssertFalse(sink.active)
    }
    @MainActor func testDeferredDeviceErrorIsThrownToClockOwner() throws {
        let device = RealtimeQueueDevice(); let sink = FaceSpeechSink(device: device)
        let queue = RealtimeSpeechQueue(speech: sink, begin: { sink.begin() })
        try queue.enqueue(Array(repeating: pcm(1), count: 11)); try queue.finish()
        device.render(); device.fail = true
        XCTAssertThrowsError(try queue.drain())
        XCTAssertFalse(queue.active); XCTAssertEqual(queue.pendingCount, 0)
    }
    @MainActor func testOutputChangeWhileProviderStillSendingPreservesOrder() throws {
        let device = RealtimeQueueDevice(); let sink = FaceSpeechSink(device: device)
        let queue = RealtimeSpeechQueue(speech: sink, begin: { sink.begin() })
        sink.onFinish = { _ = queue.playbackEnded(cancelled: $0) }
        try queue.enqueue((0..<12).map { pcm($0) })
        device.onOutputChange?()
        try queue.enqueue([pcm(12)]); try queue.finish()
        for _ in 0..<3 { device.render(); try queue.drain() }
        XCTAssertEqual(device.scheduled.map { $0.samples[0] }, (0..<13).map { Float($0) / 100 })
        XCTAssertFalse(queue.active)
    }
    @MainActor func testPendingEntryCapAndSampleCapAreFinite() throws {
        let device = RealtimeQueueDevice(); let sink = FaceSpeechSink(device: device)
        let queue = RealtimeSpeechQueue(speech: sink, begin: { sink.begin() })
        let tiny = pcm(1, count: 1)
        try queue.enqueue(Array(repeating: tiny, count: 512 + RealtimeSpeechQueue.maximumPendingFrames))
        XCTAssertEqual(queue.pendingCount, RealtimeSpeechQueue.maximumPendingFrames)
        XCTAssertThrowsError(try queue.enqueue([tiny]))
        XCTAssertEqual(queue.pendingCount, 0)
        let highRate = PCMFrame(samples: Array(repeating: 0.1, count: 192000), sampleRate: 192000, timestamp: 0)
        try queue.enqueue(Array(repeating: highRate, count: 20))
        XCTAssertEqual(queue.pendingCount, 10)
        XCTAssertThrowsError(try queue.enqueue([highRate]))
        XCTAssertFalse(queue.active)
    }

    @MainActor func testProviderBurstDoesNotFailSessionAndRetirementFencesTail() async throws {
        let tokens = FakeTokens(result: .success(.init(route: .openaiRealtime, token: "fixture", expiresAt: Date().addingTimeInterval(100), model: "test")))
        let socket = FakeSocket()
        var receive: (@MainActor (String) -> Void)?
        let voice = RealtimeVoiceSession(manager: RealtimeSessionManager(preferred: .openaiRealtime, tokens: tokens), sockets: { _, callback, _ in
            receive = callback; return socket
        })
        let device = RealtimeQueueDevice(); let sink = FaceSpeechSink(device: device)
        let queue = RealtimeSpeechQueue(speech: sink, begin: { sink.begin() })
        voice.onAudio = { try queue.enqueue($0) }
        voice.onAudioEnd = { try? queue.finish() }
        voice.onStopAudio = { queue.cancel() }
        sink.onFinish = { if queue.playbackEnded(cancelled: $0) { voice.playbackEnded(cancelled: $0) } }
        var failure: String?
        voice.onRoute = { _, reason in if let reason { failure = reason } }
        voice.begin(operation: 1)
        for _ in 0..<1000 where receive == nil { await Task.yield() }
        XCTAssertNotNil(receive)
        receive?("{\"type\":\"session.updated\"}")
        voice.submit(Utterance(operationID: 1, frames: [pcm(1)], startedAt: 0, endedAt: 1))
        let event = try JSONSerialization.data(withJSONObject: ["type": "response.output_audio.delta", "item_id": "reply", "delta": Data(repeating: 0, count: 48000).base64EncodedString()])
        for _ in 0..<25 { receive?(String(decoding: event, as: UTF8.self)) }
        receive?("{\"type\":\"response.audio.done\"}")
        XCTAssertNil(failure); XCTAssertFalse(socket.closed)
        XCTAssertEqual(queue.pendingCount, 15)
        for _ in 0..<25 { device.render(); try queue.drain() }
        XCTAssertEqual(device.scheduled.flatMap(\.samples).count, 600000)
        XCTAssertNil(failure); XCTAssertFalse(sink.active)
        voice.close()
    }

}
