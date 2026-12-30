import XCTest
@testable import FaceMac
import SoftmaxCore
@testable import Softmax

/// Native graph double. Its playback count stays monotonic after capture stops, like FaceAudioKit.
@MainActor private final class FailingPCMSource: HandsFreePCMSource {
    var isRunning = false
    var graphGeneration: UInt64 = 0
    var captureFailed = false
    var inputPeak: Float { 0 }
    var renderedPlaybackFrames: UInt64 = 0
    var handler: (@MainActor () -> Void)?
    var stops = 0
    func startCapture() { isRunning = true; graphGeneration += 1 }
    func stopCapture() { isRunning = false; stops += 1 }
    func readCapture(maximumFrames: Int) -> [Int16] { [] }
    func observeCapture(_ handler: (@MainActor () -> Void)?) { self.handler = handler }
    func releaseParkedGraph() {}
    func enqueuePlayback(_ samples: [Int16]) throws {}
    func flushPlayback() {}
}

@MainActor private final class MutePlaybackDevice: FacePlaybackDevice {
    var captureRunning = true
    var duplexFrames: Int64 = 0
    var pttFrames: Int64 = 2400
    var renderedFrames: Int64 { captureRunning ? duplexFrames : pttFrames }
    var onOutputChange: (@MainActor () -> Void)?
    func schedule(_ frame: PCMFrame, completion: @escaping @MainActor () -> Void) throws {}
    func stop() { duplexFrames = 0 }
    func flush() { stop() }
}
@MainActor private final class MuteSocket: RealtimeSocket {
    var sent: [[String: Any]] = []
    func send(_ text: String) {
        if let data = text.data(using: .utf8),
           let event = try? JSONSerialization.jsonObject(with: data) as? [String: Any] { sent.append(event) }
    }
    func close() {}
}
private struct MuteTokens: RealtimeTokenSource {
    func mint(route: VoiceRoute) async throws -> EphemeralRealtimeToken {
        .init(route: route, token: "fixture", expiresAt: Date().addingTimeInterval(100), model: "test")
    }
}

@MainActor final class HandsFreeMutePlaybackTests: XCTestCase {
    func testMuteSamplesDuplexAndTruncatesBeforeCaptureSwitchesToPTTClock() async throws {
        // Provider has finished, but only 600 ms of its two-second reply was heard.
        let shell = ShellModel(testing: true), device = MutePlaybackDevice(), socket = MuteSocket()
        shell.replies.modes.voice = true
        shell.replies.modes.outputMuted = false
        shell.faceHost = FaceHost(shell: shell, playbackDevice: device)
        shell.handsFree = true // Select before wiring the owner; no real hardware starts in this fixture.
        var receive: (@MainActor (String) -> Void)?
        let session = RealtimeVoiceSession(manager: RealtimeSessionManager(preferred: .openaiRealtime, tokens: MuteTokens()),
            sockets: { _, handler, _ in receive = handler; return socket })
        var truncationAtHardwareStop: Int?
        let voice = AppRealtimeVoice(shell: shell, session: session, stopHandsFreeCapture: {
            truncationAtHardwareStop = socket.sent.last { $0["type"] as? String == "conversation.item.truncate" }?["audio_end_ms"] as? Int
            device.captureRunning = false // Real stopCapture releases the duplex graph and switches clocks.
        })
        shell.realtimeVoice = voice
        defer { voice.close() }
        var heard: [Int] = []
        session.onEvent = { event in
            if case .position(_, _, let played, _, _) = event { heard.append(played) }
        }
        session.warm()
        for _ in 0..<1000 { if receive != nil { break }; await Task.yield() }
        XCTAssertNotNil(receive)
        receive?("{\"type\":\"session.updated\"}")
        session.openSpeechSession(id: String(repeating: "d", count: 32), route: VoiceRoute.openaiRealtime.rawValue) { XCTAssertTrue($0) }
        session.begin(operation: 1)
        session.submit(Utterance(operationID: 1, frames: [PCMFrame(samples: [0.1], sampleRate: 24000, timestamp: 0)], startedAt: 0, endedAt: 0.1))
        let audio = try JSONSerialization.data(withJSONObject: ["type": "response.output_audio.delta",
            "item_id": "duplex-reply", "delta": Data(count: 96_000).base64EncodedString()])
        receive?(String(decoding: audio, as: UTF8.self))
        receive?("{\"type\":\"response.done\"}")
        XCTAssertTrue(shell.faceHost.speech.active)
        device.duplexFrames = 14_400
        shell.handsFree = true
        shell.handsFreeLive = true; shell.faceHost.liveMicrophone = true
        shell.ptt.handle(.press) // The real app shortcut invokes captureModeChanged synchronously.
        XCTAssertFalse(shell.handsFree); XCTAssertFalse(shell.handsFreeLive)
        XCTAssertFalse(device.captureRunning); XCTAssertFalse(shell.faceHost.speech.active)
        XCTAssertEqual(heard.last, 600)
        XCTAssertEqual(truncationAtHardwareStop, 600)
        let truncations = socket.sent.filter { $0["type"] as? String == "conversation.item.truncate" }
        XCTAssertEqual(truncations.count, 1)
        XCTAssertEqual(truncations.first?["item_id"] as? String, "duplex-reply")
        XCTAssertEqual(truncations.first?["audio_end_ms"] as? Int, 600)
    }

    func testSecondUtteranceWhileProviderConnectsReplacesInputAndStaysLive() async throws {
        let shell = ShellModel(testing: true), socket = MuteSocket()
        shell.handsFree = true
        var receive: (@MainActor (String) -> Void)?
        let session = RealtimeVoiceSession(manager: RealtimeSessionManager(preferred: .openaiRealtime, tokens: MuteTokens()),
            sockets: { _, handler, _ in receive = handler; return socket })
        let voice = AppRealtimeVoice(shell: shell, session: session, stopHandsFreeCapture: {})
        shell.realtimeVoice = voice
        defer { voice.close() }
        shell.ptt.permissionProvider = {
            PermissionSnapshot(microphone: .granted, inputMonitoring: true, accessibility: true)
        }
        voice.showHandsFreeLive(true)
        var time = 0.0
        func speak(_ level: Float) {
            for value in [level] + Array(repeating: Float(0), count: 6) {
                voice.handsFreeFrame(PCMFrame(samples: Array(repeating: value, count: 2400), sampleRate: 24000, timestamp: time))
                time += 0.1
            }
        }
        speak(0.2) // the token is still being minted
        for _ in 0..<1000 { if receive != nil { break }; await Task.yield() }
        XCTAssertNotNil(receive)
        speak(0.3) // the provider handshake is still pending
        XCTAssertTrue(shell.handsFree); XCTAssertTrue(shell.handsFreeLive)
        receive?("{\"type\":\"session.updated\"}")
        session.openSpeechSession(id: String(repeating: "d", count: 32), route: VoiceRoute.openaiRealtime.rawValue) { XCTAssertTrue($0) }
        XCTAssertEqual(socket.sent.filter { $0["type"] as? String == "input_audio_buffer.commit" }.count, 1)
        let uploaded = socket.sent.reduce(0) { total, event in
            guard event["type"] as? String == "input_audio_buffer.append", let audio = event["audio"] as? String else { return total }
            return total + (Data(base64Encoded: audio)?.count ?? 0)
        }
        XCTAssertEqual(Double(uploaded), 24_000 * 2 * 0.7, accuracy: 8, "only the newer utterance is delivered")
    }

    func testCaptureFailureTruncatesAtDuplexPositionBeforeReleasingTheGraph() async throws {
        try await assertFailureTruncates { $0.captureFailed = true }
    }

    func testLostGraphTruncatesAtDuplexPositionBeforeReleasingTheGraph() async throws {
        // A device change whose rebuild failed: the kit is already stopped when the poll sees it.
        try await assertFailureTruncates { $0.isRunning = false; $0.graphGeneration += 1 }
    }

    private func assertFailureTruncates(_ breakGraph: (FailingPCMSource) -> Void) async throws {
        let shell = ShellModel(testing: true), source = FailingPCMSource(), socket = MuteSocket()
        let duplex = HandsFreeDuplex(kit: source)
        shell.replies.modes.voice = true
        shell.replies.modes.outputMuted = false
        shell.faceHost = FaceHost(shell: shell, playbackDevice: CaptureModePlayback(duplex: duplex))
        shell.handsFree = true
        var receive: (@MainActor (String) -> Void)?
        let session = RealtimeVoiceSession(manager: RealtimeSessionManager(preferred: .openaiRealtime, tokens: MuteTokens()),
            sockets: { _, handler, _ in receive = handler; return socket })
        func truncations() -> [[String: Any]] {
            socket.sent.filter { $0["type"] as? String == "conversation.item.truncate" }
        }
        var truncationAtHardwareStop: Int?
        let voice = AppRealtimeVoice(shell: shell, session: session, stopHandsFreeCapture: {
            truncationAtHardwareStop = truncations().last?["audio_end_ms"] as? Int
            duplex.stopCapture()
        })
        shell.realtimeVoice = voice
        defer { voice.close(); duplex.stopCapture() }
        duplex.onFailure = { [weak shell] in shell?.handsFree = false } // The app's wiring.
        try duplex.startCapture()
        session.warm()
        for _ in 0..<1000 { if receive != nil { break }; await Task.yield() }
        XCTAssertNotNil(receive)
        receive?("{\"type\":\"session.updated\"}")
        session.openSpeechSession(id: String(repeating: "d", count: 32), route: VoiceRoute.openaiRealtime.rawValue) { XCTAssertTrue($0) }
        session.begin(operation: 1)
        session.submit(Utterance(operationID: 1, frames: [PCMFrame(samples: [0.1], sampleRate: 24000, timestamp: 0)], startedAt: 0, endedAt: 0.1))
        let audio = try JSONSerialization.data(withJSONObject: ["type": "response.output_audio.delta",
            "item_id": "duplex-reply", "delta": Data(count: 96_000).base64EncodedString()])
        receive?(String(decoding: audio, as: UTF8.self))
        receive?("{\"type\":\"response.done\"}")
        XCTAssertTrue(shell.faceHost.speech.active)
        shell.handsFreeLive = true; shell.faceHost.liveMicrophone = true
        source.renderedPlaybackFrames = 14_400
        breakGraph(source)
        try XCTUnwrap(source.handler)() // The capture wakeup polls the graph synchronously.
        XCTAssertFalse(shell.handsFree); XCTAssertFalse(shell.handsFreeLive)
        XCTAssertFalse(duplex.ownsPlayback); XCTAssertFalse(shell.faceHost.speech.active)
        XCTAssertNil(source.handler); XCTAssertGreaterThan(source.stops, 0)
        XCTAssertEqual(truncationAtHardwareStop, 600)
        XCTAssertEqual(truncations().count, 1)
        XCTAssertEqual(truncations().first?["audio_end_ms"] as? Int, 600)
    }
}
