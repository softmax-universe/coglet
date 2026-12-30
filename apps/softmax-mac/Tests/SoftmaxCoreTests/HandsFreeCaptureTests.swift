import XCTest
@testable import FaceMac
@testable import SoftmaxCore

@MainActor private final class DuplexCapture: AudioCapture {
    let frames = AsyncStream<PCMFrame> { _ in }
    var inputLevel: Float = 0
    var captureFailed = false
    var starts = 0, stops = 0
    func start() throws { starts += 1 }
    func stop() -> [PCMFrame] { stops += 1; return [] }
}
@MainActor private final class TonePCMSource: CapturePCMSource {
    var isRunning = false
    var graphGeneration: UInt64 = 0
    var captureFailed = false
    var inputPeak: Float { 0.5 }
    var samples: [Int16] = []
    func startCapture() throws { isRunning = true; graphGeneration += 1 }
    func stopCapture() { isRunning = false; samples = [] }
    func releaseParkedGraph() {}
    func readCapture(maximumFrames: Int) -> [Int16] { defer { samples = [] }; return samples }
}
@MainActor final class HandsFreeCaptureTests: XCTestCase, @unchecked Sendable {
    func testOptInContinuousCaptureSegmentsWhilePTTIsIdleAndStopFencesFrames() throws {
        let audio = DuplexCapture(), capture = HandsFreeCapture { DuplexCapture() }
        XCTAssertFalse(capture.isOpen)
        let mic = HandsFreeCapture { audio }
        var begins: [UInt64] = [], submitted: [Utterance] = [], uploaded = 0
        mic.onBegin = { begins.append($0) }
        mic.onFrame = { _, _ in uploaded += 1 }
        mic.onSubmit = { submitted.append($0) }
        func frame(_ value: Float, _ time: Double) -> PCMFrame {
            PCMFrame(samples: Array(repeating: value, count: 2400), sampleRate: 24000, timestamp: time)
        }
        try mic.start()
        XCTAssertTrue(mic.isOpen); XCTAssertEqual(audio.starts, 1)
        mic.consume(frame(0, 0)); XCTAssertTrue(begins.isEmpty)
        mic.consume(frame(0.2, 0.1))
        for n in 2...8 { mic.consume(frame(0, Double(n) / 10)) }
        XCTAssertEqual(submitted.count, 1); XCTAssertEqual(begins.count, 1)
        XCTAssertTrue(mic.isOpen, "reply generation must not close hardware capture")
        mic.consume(frame(0.2, 0.9))
        XCTAssertEqual(begins.count, 2, "new speech can barge in while a reply is pending")
        XCTAssertGreaterThan(begins[1], begins[0])
        let before = uploaded
        mic.stop(); mic.consume(frame(0.2, 2))
        XCTAssertFalse(mic.isOpen); XCTAssertEqual(uploaded, before); XCTAssertEqual(audio.stops, 1)
    }
    func testReenabledCaptureStillDeliversFramesThroughTheAsyncStream() async throws {
        let source = TonePCMSource()
        var adapters: [EngineAudioCapture] = []
        let mic = HandsFreeCapture {
            let adapter = EngineAudioCapture(source: source, automaticPolling: false, retainsUtterance: false)
            adapters.append(adapter)
            return adapter
        }
        for lifetime in 1...3 {
            let heard = expectation(description: "speech heard in lifetime \(lifetime)")
            mic.onBegin = { _ in heard.fulfill() }
            try mic.start()
            source.samples = Array(repeating: 16384, count: 2400)
            adapters.last?.poll()
            await fulfillment(of: [heard], timeout: 1)
            mic.stop()
            XCTAssertFalse(source.isRunning)
        }
        XCTAssertEqual(adapters.count, 3)
    }
}
