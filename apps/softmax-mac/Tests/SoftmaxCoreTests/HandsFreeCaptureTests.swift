import XCTest
import FaceMac
@testable import SoftmaxCore

@MainActor private final class DuplexCapture: AudioCapture {
    let frames = AsyncStream<PCMFrame> { _ in }
    var inputLevel: Float = 0
    var captureFailed = false
    var starts = 0, stops = 0
    func start() throws { starts += 1 }
    func stop() -> [PCMFrame] { stops += 1; return [] }
}
@MainActor final class HandsFreeCaptureTests: XCTestCase {
    func testOptInContinuousCaptureSegmentsWhilePTTIsIdleAndStopFencesFrames() throws {
        let audio = DuplexCapture(), capture = HandsFreeCapture(audio: DuplexCapture())
        XCTAssertFalse(capture.isOpen)
        let mic = HandsFreeCapture(audio: audio)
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
}
