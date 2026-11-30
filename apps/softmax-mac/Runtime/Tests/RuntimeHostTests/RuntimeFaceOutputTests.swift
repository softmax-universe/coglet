import Foundation
import XCTest
import CogletTypes
import CogletSurface
import SoftmaxCore
import FaceMac
@testable import SoftmaxRuntime

@MainActor final class RuntimeNativePlaybackDevice: FacePlaybackDevice {
    var renderedFrames: Int64 = 0
    var callbacks: [@MainActor () -> Void] = []
    func schedule(_ frame: PCMFrame, completion: @escaping @MainActor () -> Void) throws { callbacks.append(completion) }
    func stop() { renderedFrames = 0 }
}
@MainActor final class RuntimeNativeKeys: PushToTalkKeySource {
    var onEvent: ((PushToTalkKeyEvent) -> Void)?
    func start() -> Bool { true }
    func stop() {}
}
@MainActor final class RuntimeNativeCapture: AudioCapture {
    let frames = AsyncStream<PCMFrame> { $0.finish() }
    var inputLevel: Float { 0 }
    func start() throws {}
    func stop() -> [PCMFrame] { [] }
}
@MainActor final class RuntimeNativeSynthesis: LocalSpeechSynthesis {
    func synthesize(_ text: String, completion: @escaping @MainActor (Result<[PCMFrame], Swift.Error>) -> Void) -> (@MainActor () -> Void) {
        completion(.success([PCMFrame(samples: [0.1, -0.1], sampleRate: 16000, timestamp: 0)])); return {}
    }
}

final class RuntimeFaceOutputTests: XCTestCase {
    @MainActor func testTerminationPermanentlyFencesBothResumePathsAndLateReceipts() throws {
        var stops = 0
        let output = RuntimeFaceOutput { stops += 1 }
        output.resume()
        let played = action(0), pending = action(1)
        try output.admit(played); try output.admit(pending)
        output.complete(played, error: nil)
        let oldEpoch = output.epoch
        output.terminate()
        XCTAssertEqual(stops, 1, "native stop is synchronous")
        output.terminate()
        XCTAssertEqual(stops, 1, "repeated termination is idempotent")
        XCTAssertFalse(output.resume(ifCurrent: oldEpoch))
        XCTAssertFalse(output.resume(ifCurrent: output.epoch))
        output.resume()
        XCTAssertThrowsError(try output.preflight())
        XCTAssertThrowsError(try output.admit(action(2)))
        output.complete(pending, error: nil)
        let receipts = output.drain()
        XCTAssertEqual(receipts.count, 2)
        guard case .succeeded = try XCTUnwrap(receipts.first { $0.action == played }).result else { return XCTFail("played success immutable") }
        guard case .failed(let error) = try XCTUnwrap(receipts.first { $0.action == pending }).result else { return XCTFail("late callback cannot succeed") }
        XCTAssertEqual(error.code, "cancelled")
    }
    @MainActor func testNewCaptureInStreamGapFencesDelayedChunk() throws {
        let keys = RuntimeNativeKeys()
        let ptt = PushToTalk(keys: keys, audio: RuntimeNativeCapture())
        ptt.permissions = .init(microphone: .granted, inputMonitoring: .granted); ptt.start()
        let device = RuntimeNativePlaybackDevice()
        let player = RuntimeSpeechPlayback(session: FacePlaybackSession(ptt: ptt, speech: FaceSpeechSink(device: device)), synthesis: RuntimeNativeSynthesis())
        ptt.stopPlayback = { player.stop() }
        player.enqueue(text: "first", stream: "gap", chunk: 0, final: false) { _ in }
        device.renderedFrames = 2; try XCTUnwrap(device.callbacks.last)()
        XCTAssertEqual(ptt.state, .idle)
        keys.onEvent?(.press)
        XCTAssertEqual(ptt.state, .listening)
        var delayedResult: String?
        player.enqueue(text: "old continuation", stream: "gap", chunk: 1, final: true) { delayedResult = $0 }
        XCTAssertEqual(ptt.state, .listening, "old output must not cancel new capture")
        XCTAssertEqual(device.callbacks.count, 1, "no old stream PCM after new capture")
        XCTAssertEqual(delayedResult, "conflict")
        player.stop(); ptt.shutdown()
    }
    @MainActor func testPlayedBackReceiptSurvivesStopBeforeReconciliation() throws {
        let output = RuntimeFaceOutput {}
        output.resume()
        let request = action(0)
        try output.admit(request)
        output.complete(request, error: nil)
        output.suspend()
        let receipts = output.drain()
        XCTAssertEqual(receipts.count, 1)
        let receipt = try XCTUnwrap(receipts.first)
        guard case .succeeded = receipt.result else { return XCTFail("Native success is immutable") }
    }
    private func action(_ index: Int, epoch: UInt64 = 1) -> RuntimeAction {
        RuntimeAction(action: .record([("capability", .text("speech.speak_chunk")),
            ("coglet", .text("coglet:echo")), ("id", .text(String(format: "%032x", index))),
            ("args", .record([("text", .text("hello")), ("stream", .text("s")),
                             ("chunk", .unsigned(0)), ("final", .boolean(true))]))]), epoch: epoch)
    }
    @MainActor func testBoundedAdmissionExactlyOnceAndStaleCompletion() throws {
        let output = RuntimeFaceOutput {}
        XCTAssertThrowsError(try output.admit(action(0)))
        output.resume()
        let requests = (0..<16).map { action($0) }
        for request in requests { try output.admit(request) }
        XCTAssertThrowsError(try output.preflight())
        XCTAssertThrowsError(try output.admit(action(16)))
        output.complete(requests[0], error: nil)
        output.complete(requests[0], error: "unavailable")
        XCTAssertFalse(output.isLive(requests[0]))
        let receipts = output.drain()
        XCTAssertEqual(receipts.count, 1)
        guard case .succeeded = receipts[0].result else { return XCTFail("First receipt must win") }
        output.suspend()
        output.complete(requests[1], error: nil)
        let cancelled = output.drain()
        XCTAssertEqual(cancelled.count, 15)
        for receipt in cancelled {
            guard case .failed(let error) = receipt.result else { return XCTFail("Stopped output cannot succeed") }
            XCTAssertEqual(error.code, "cancelled")
        }
        output.resume()
        let replacement = action(0, epoch: 2)
        try output.admit(replacement)
        output.complete(requests[0], error: nil)
        XCTAssertTrue(output.drain().isEmpty)
        XCTAssertTrue(output.isLive(replacement))
        output.suspend()
    }
}
