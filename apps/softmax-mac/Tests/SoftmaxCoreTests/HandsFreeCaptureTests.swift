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
    /// Wired as the app wires them: a pause and more speech during a slow handshake must keep
    /// the microphone and the socket, and deliver the newer utterance.
    func testSecondUtteranceDuringProviderSetupKeepsCaptureOpenAndIsDelivered() async throws {
        for route in [VoiceRoute.openaiRealtime, .geminiLive] {
            let h = SessionSocketHarness(), audio = DuplexCapture()
            let tokens = FakeTokens(result: .success(.init(route: route, token: "ephemeral-test",
                expiresAt: Date().addingTimeInterval(100), model: "test")))
            let voice = RealtimeVoiceSession(manager: RealtimeSessionManager(preferred: route, tokens: tokens), sockets: h.make)
            voice.requiresSessionAdmission = true
            let mic = HandsFreeCapture { audio }
            mic.onBegin = { voice.replaceTurn(operation: $0) }
            mic.onFrame = { voice.liveFrame($0, operation: $1) }
            mic.onSubmit = { voice.submit($0) }
            voice.onSocketClosed = { mic.stop() }
            var time = 0.0
            func speak(_ level: Float) {
                for value in [level] + Array(repeating: Float(0), count: 6) {
                    mic.consume(PCMFrame(samples: Array(repeating: value, count: 2400), sampleRate: 24000, timestamp: time))
                    time += 0.1
                }
            }
            func uploadedBytes() -> Int {
                h.socket.sent.reduce(0) { total, message in
                    let gemini = ((message["realtimeInput"] as? [String: Any])?["audio"] as? [String: Any])?["data"] as? String
                    let openai = message["type"] as? String == "input_audio_buffer.append" ? message["audio"] as? String : nil
                    return total + ((gemini ?? openai).flatMap { Data(base64Encoded: $0)?.count } ?? 0)
                }
            }
            try mic.start()
            speak(0.2) // while the token is still being minted
            for _ in 0..<1000 where h.receive == nil { await Task.yield() }
            XCTAssertNotNil(h.receive)
            speak(0.3) // while the provider handshake is still pending
            XCTAssertTrue(mic.isOpen); XCTAssertFalse(h.socket.closed); XCTAssertEqual(h.requests, 1)
            h.receive?(route == .openaiRealtime ? "{\"type\":\"session.updated\"}" : "{\"setupComplete\":{}}")
            XCTAssertEqual(uploadedBytes(), 0, "nothing leaves before admission")
            voice.openSpeechSession(id: "hands-free", route: route.rawValue) { XCTAssertTrue($0) }
            // One 0.7 s utterance of PCM16, at the provider's rate: not zero, and not both.
            let expected = (route == .openaiRealtime ? 24_000 : 16_000) * 2 * 7 / 10
            XCTAssertEqual(Double(uploadedBytes()), Double(expected), accuracy: 8)
            if route == .openaiRealtime {
                XCTAssertEqual(h.socket.types.filter { $0 == "input_audio_buffer.commit" }.count, 1)
            } else {
                XCTAssertEqual(h.socket.sent.filter { ($0["realtimeInput"] as? [String: Any])?["audioStreamEnd"] != nil }.count, 1)
            }
            XCTAssertTrue(mic.isOpen)
            mic.stop(); voice.close()
        }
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
