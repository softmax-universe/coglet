import XCTest
import FaceMac
@testable import SoftmaxCore

@MainActor private final class DuplexCapture: AudioCapture {
    let (frames, continuation) = AsyncStream.makeStream(of: PCMFrame.self)
    var inputLevel: Float = 0
    var captureFailed = false
    var starts = 0, stops = 0
    func start() throws { starts += 1 }
    func stop() -> [PCMFrame] { stops += 1; return [] }
}
@MainActor final class HandsFreeCaptureTests: XCTestCase {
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
    /// Frames go through the real stream: stopping cancels its consumer, which ends that stream.
    func testReenabledCaptureStillDeliversFramesThroughTheAsyncStream() async throws {
        var adapters: [DuplexCapture] = []
        let mic = HandsFreeCapture {
            adapters.append(DuplexCapture())
            return adapters[adapters.count - 1]
        }
        var begins = 0
        mic.onBegin = { _ in begins += 1 }
        for lifetime in 1...3 {
            try mic.start()
            adapters[adapters.count - 1].continuation.yield(PCMFrame(samples: Array(repeating: 0.2, count: 2400),
                sampleRate: 24000, timestamp: ProcessInfo.processInfo.systemUptime))
            for _ in 0..<200 where begins < lifetime { try await Task.sleep(for: .milliseconds(5)) }
            XCTAssertEqual(begins, lifetime, "no speech heard in capture lifetime \(lifetime)")
            mic.stop()
        }
        XCTAssertEqual(adapters.count, 3)
    }
}
