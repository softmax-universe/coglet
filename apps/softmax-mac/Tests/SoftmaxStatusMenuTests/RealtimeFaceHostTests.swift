import XCTest
import FaceMac
import SoftmaxCore
@testable import Softmax

@MainActor private final class RealtimeHostDevice: FacePlaybackDevice {
    var renderedFrames: Int64 = 0
    var onOutputChange: (@MainActor () -> Void)?
    var samples: [Float] = []
    var waiting: [(Int, @MainActor () -> Void)] = []
    func schedule(_ frame: PCMFrame, completion: @escaping @MainActor () -> Void) throws {
        samples += frame.samples; waiting.append((frame.samples.count, completion))
    }
    func render() {
        let next = waiting.removeFirst(); renderedFrames += Int64(next.0); next.1()
    }
    func stop() { renderedFrames = 0; waiting.removeAll() }
    func flush() { stop() }
}

final class RealtimeFaceHostTests: XCTestCase {
    private func reply() -> [PCMFrame] {
        (0..<25).map { PCMFrame(samples: Array(repeating: Float($0) / 100, count: 24000), sampleRate: 24000, timestamp: 0) }
    }
    @MainActor func testHostBuffersTwentyFiveSecondsAndFinishesAfterLastRender() throws {
        let shell = ShellModel(testing: true); let device = RealtimeHostDevice()
        let host = FaceHost(shell: shell, playbackDevice: device)
        let frames = reply()
        XCTAssertNoThrow(try host.enqueueRealtime(frames), "provider's onAudio must not throw on native capacity")
        host.finishRealtime()
        XCTAssertEqual(device.samples.count, 240000); XCTAssertTrue(host.speech.active)
        for index in 0..<25 {
            device.render(); host.stepSpeechClock()
            XCTAssertEqual(host.speech.active, index < 24)
        }
        XCTAssertEqual(device.samples, frames.flatMap(\.samples))
        host.stopRealtime()
    }
    @MainActor func testShellStopClearsTailEvenAfterOutputChangeAndAllowsFreshReply() throws {
        let shell = ShellModel(testing: true); let device = RealtimeHostDevice()
        let host = FaceHost(shell: shell, playbackDevice: device)
        try host.enqueueRealtime(reply()); host.finishRealtime()
        device.onOutputChange?()
        shell.stopFacePlayback?()
        host.stepSpeechClock()
        XCTAssertEqual(device.samples.count, 240000)
        XCTAssertFalse(host.speech.active)
        try host.enqueueRealtime([reply()[24]]); host.finishRealtime()
        device.render(); host.stepSpeechClock()
        XCTAssertEqual(device.samples.count, 264000); XCTAssertFalse(host.speech.active)
    }
    @MainActor func testHostOutputContinuationAfterProviderEndDoesNotReviveMutedTail() throws {
        let shell = ShellModel(testing: true); let device = RealtimeHostDevice()
        let host = FaceHost(shell: shell, playbackDevice: device)
        try host.enqueueRealtime(reply()); host.finishRealtime()
        device.onOutputChange?(); host.stepSpeechClock()
        XCTAssertTrue(host.speech.active)
        XCTAssertEqual(device.samples.count, 480000)
        host.silenceReply(); device.onOutputChange?(); host.stepSpeechClock()
        XCTAssertFalse(host.speech.active)
        XCTAssertEqual(device.samples.count, 480000)
    }
    @MainActor func testHostOutputChangeSchedulesWholePendingTailAfterProviderFinished() throws {
        let shell = ShellModel(testing: true); let device = RealtimeHostDevice()
        let host = FaceHost(shell: shell, playbackDevice: device)
        let frames = reply()
        try host.enqueueRealtime(frames); host.finishRealtime()
        device.onOutputChange?(); host.stepSpeechClock()
        for _ in 0..<15 { device.render(); host.stepSpeechClock() }
        XCTAssertEqual(device.samples, frames.flatMap(\.samples))
        XCTAssertFalse(host.speech.active)
    }
    @MainActor func testNewCaptureStopHookFencesPendingAudio() throws {
        let shell = ShellModel(testing: true); let device = RealtimeHostDevice()
        let host = FaceHost(shell: shell, playbackDevice: device)
        try host.enqueueRealtime(reply())
        // PushToTalk invokes this hook synchronously before opening capture.
        let stopPlayback = try XCTUnwrap(shell.ptt.stopPlayback, "capture must have a real playback fence")
        stopPlayback()
        device.onOutputChange?(); host.stepSpeechClock()
        XCTAssertFalse(host.speech.active); XCTAssertEqual(device.samples.count, 240000)
        XCTAssertNil(shell.stopFacePlayback)
        // The capture fence must clear the old tail without poisoning a later reply.
        try host.enqueueRealtime([reply()[24]]); host.finishRealtime()
        device.render(); host.stepSpeechClock()
        XCTAssertEqual(device.samples.count, 264000); XCTAssertFalse(host.speech.active)
    }
    @MainActor func testSessionRetirementClearsTailAfterOutputChange() throws {
        let shell = ShellModel(testing: true); let device = RealtimeHostDevice()
        let host = FaceHost(shell: shell, playbackDevice: device)
        try host.enqueueRealtime(reply()); host.finishRealtime()
        device.onOutputChange?(); host.retireRealtime(); host.stepSpeechClock()
        XCTAssertFalse(host.speech.active); XCTAssertEqual(device.samples.count, 240000)
        try host.enqueueRealtime([reply()[0]])
        XCTAssertTrue(host.speech.active)
        host.stopRealtime()
    }

}
