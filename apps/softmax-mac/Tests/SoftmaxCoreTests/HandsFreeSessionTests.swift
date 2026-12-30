import XCTest
import Foundation
import FaceMac
#if canImport(FoundationNetworking)
import FoundationNetworking
#endif
@testable import SoftmaxCore

@MainActor private final class HandsFreeSocket: RealtimeSocket {
    var closed = false
    var sent: [[String: Any]] = []
    func send(_ text: String) {
        if let data = text.data(using: .utf8),
           let event = try? JSONSerialization.jsonObject(with: data) as? [String: Any] { sent.append(event) }
    }
    func close() { closed = true }
}
<<<<<<< bf7a26e1acb49e4c5e4c21d373065aa964a22cb8
@MainActor private final class HandsFreeSessionHarness {
=======
@MainActor private final class HandsFreeSessionSocketHarness {
>>>>>>> 54d4f3ec8dbd7312ee24f0819e0c3ea76f6e4b73
    let socket = HandsFreeSocket()
    var receive: (@MainActor (String) -> Void)?
    var requests = 0
    func make(_ request: URLRequest, _ receive: @escaping @MainActor (String) -> Void,
              _ disconnected: @escaping @MainActor () -> Void) -> any RealtimeSocket {
        requests += 1; self.receive = receive; return socket
    }
}
private struct HandsFreeTokens: RealtimeTokenSource {
    let route: VoiceRoute
    func mint(route: VoiceRoute) async throws -> EphemeralRealtimeToken {
        .init(route: route, token: "fixture", expiresAt: Date().addingTimeInterval(100), model: "test")
    }
}
@MainActor final class HandsFreeSessionTests: XCTestCase, @unchecked Sendable {
<<<<<<< bf7a26e1acb49e4c5e4c21d373065aa964a22cb8
    private func session(_ h: HandsFreeSessionHarness, route: VoiceRoute) -> RealtimeVoiceSession {
        RealtimeVoiceSession(manager: RealtimeSessionManager(preferred: route, tokens: HandsFreeTokens(route: route)), sockets: h.make)
    }
    private func settle(_ h: HandsFreeSessionHarness) async {
=======
    private func session(_ h: HandsFreeSessionSocketHarness, route: VoiceRoute) -> RealtimeVoiceSession {
        RealtimeVoiceSession(manager: RealtimeSessionManager(preferred: route, tokens: HandsFreeTokens(route: route)), sockets: h.make)
    }
    private func settle(_ h: HandsFreeSessionSocketHarness) async {
>>>>>>> 54d4f3ec8dbd7312ee24f0819e0c3ea76f6e4b73
        for _ in 0..<1000 { if h.receive != nil { return }; await Task.yield() }
        XCTFail("socket did not start")
    }
    func testFinishedReplyBargeInTruncatesAfterSynchronousPlaybackStop() async throws {
<<<<<<< bf7a26e1acb49e4c5e4c21d373065aa964a22cb8
        let h = HandsFreeSessionHarness(), voice = session(h, route: .openaiRealtime)
=======
        let h = HandsFreeSessionSocketHarness(), voice = session(h, route: .openaiRealtime)
>>>>>>> 54d4f3ec8dbd7312ee24f0819e0c3ea76f6e4b73
        voice.requiresSessionAdmission = true
        voice.warm(); await settle(h)
        h.receive?("{\"type\":\"session.updated\"}")
        let id = String(repeating: "b", count: 32)
        voice.openSpeechSession(id: id, route: VoiceRoute.openaiRealtime.rawValue) { XCTAssertTrue($0) }
        let speech = PCMFrame(samples: Array(repeating: 0.1, count: 2400), sampleRate: 24000, timestamp: 0)
        voice.begin(operation: 1)
        voice.submit(Utterance(operationID: 1, frames: [speech], startedAt: 0, endedAt: 0.1))
        var audioReceived = false, providerFinished = false, stopped = false
        voice.onAudio = { _ in audioReceived = true }
        voice.onTurnFinished = { providerFinished = true }
        let audio = try JSONSerialization.data(withJSONObject: ["type": "response.output_audio.delta",
            "item_id": "buffered-reply", "delta": Data(count: 96_000).base64EncodedString()])
        h.receive?(String(decoding: audio, as: UTF8.self))
        voice.renderedFrames(12_000)
        h.receive?("{\"type\":\"response.done\"}")
        XCTAssertTrue(audioReceived); XCTAssertTrue(providerFinished)
        let incarnation = voice.incarnation
        voice.onStopAudio = {
            stopped = true
            voice.renderedFrames(14_400) // Final stop sample: 600 ms of the buffered 2000 ms reply.
            voice.playbackEnded(cancelled: true) // FaceHost completes synchronously on stop.
        }
        voice.interrupt()
        XCTAssertTrue(stopped)
        let truncations = h.socket.sent.filter { $0["type"] as? String == "conversation.item.truncate" }
        XCTAssertEqual(truncations.count, 1)
        XCTAssertEqual(truncations.first?["item_id"] as? String, "buffered-reply")
        XCTAssertEqual(truncations.first?["audio_end_ms"] as? Int, 600)
        XCTAssertEqual(voice.incarnation, incarnation)
        XCTAssertEqual(voice.admittedSession, id)
        XCTAssertFalse(h.socket.closed)
        voice.begin(operation: 2)
        XCTAssertEqual(h.requests, 1)
        voice.close()
    }
    func testGeminiBargeInUploadsBeforeAcknowledgementAndFencesOldOutput() async throws {
        // Exercise both live capture and release-only input before the server can
        // acknowledge interruption: Gemini's VAD cannot interrupt without audio.
        for live in [true, false] {
<<<<<<< bf7a26e1acb49e4c5e4c21d373065aa964a22cb8
            let h = HandsFreeSessionHarness(), voice = session(h, route: .geminiLive)
=======
            let h = HandsFreeSessionSocketHarness(), voice = session(h, route: .geminiLive)
>>>>>>> 54d4f3ec8dbd7312ee24f0819e0c3ea76f6e4b73
            voice.requiresSessionAdmission = true
            voice.warm(); await settle(h)
            h.receive?("{\"setupComplete\":{}}")
            let id = String(repeating: "c", count: 32)
            voice.openSpeechSession(id: id, route: VoiceRoute.geminiLive.rawValue) { XCTAssertTrue($0) }
            let speech = PCMFrame(samples: Array(repeating: 0.1, count: 2400), sampleRate: 24000, timestamp: 0)
            let utterance = { (operation: UInt64) in
                Utterance(operationID: operation, frames: [speech], startedAt: 0, endedAt: 0.1)
            }
            func audioMessages() -> Int {
                h.socket.sent.filter { ($0["realtimeInput"] as? [String: Any])?["audio"] != nil }.count
            }
            func commits() -> Int {
                h.socket.sent.filter { ($0["realtimeInput"] as? [String: Any])?["audioStreamEnd"] as? Bool == true }.count
            }
            voice.begin(operation: 1); voice.submit(utterance(1))
            let incarnation = voice.incarnation
            var audio = 0, replies = 0, finished = 0, events = 0
            voice.onAudio = { _ in audio += 1 }
            voice.onReplyText = { _, _ in replies += 1 }
            voice.onTurnFinished = { finished += 1 }
            voice.onEvent = { _ in events += 1 }
            let oldOutput = try JSONSerialization.data(withJSONObject: ["serverContent": [
                "modelTurn": ["parts": [["inlineData": ["data": Data(count: 4800).base64EncodedString()]]]],
                "outputTranscription": ["text": "old reply"]]])
            h.receive?(String(decoding: oldOutput, as: UTF8.self))
            XCTAssertEqual(audio, 1)
            voice.onStopAudio = { voice.playbackEnded(cancelled: true) }
            voice.interrupt(); voice.begin(operation: 2)
            let before = audioMessages(), eventCount = events
            if live {
                voice.liveFrame(speech, operation: 2)
                XCTAssertGreaterThan(audioMessages(), before, "VAD must receive audio before interruption ack")
            }
            voice.submit(utterance(2))
            XCTAssertGreaterThan(audioMessages(), before, "release-only audio must also reach VAD")
            let uploaded = audioMessages()
            XCTAssertEqual(commits(), 1, "new commit waits for old output to drain")
            h.receive?(String(decoding: oldOutput, as: UTF8.self))
            XCTAssertEqual(audio, 1); XCTAssertEqual(replies, 1)
            XCTAssertEqual(events, eventCount); XCTAssertEqual(finished, 0)
            // Only acknowledge after the assertions above prove audio was sent.
            h.receive?("{\"serverContent\":{\"interrupted\":true}}")
            XCTAssertEqual(commits(), 2)
            XCTAssertEqual(audioMessages(), uploaded, "ack must not replay the uploaded prefix")
            XCTAssertEqual(finished, 0)
            let ackEvents = events
            h.receive?("{\"serverContent\":{\"turnComplete\":true}}")
            XCTAssertEqual(finished, 0, "the interrupted turn's completion must not end the new turn")
            XCTAssertEqual(events, ackEvents)
            h.receive?(String(decoding: oldOutput, as: UTF8.self))
            XCTAssertEqual(audio, 2); XCTAssertEqual(replies, 2)
            h.receive?("{\"serverContent\":{\"turnComplete\":true}}")
            XCTAssertEqual(finished, 1)
            XCTAssertEqual(voice.incarnation, incarnation)
            XCTAssertEqual(voice.admittedSession, id)
            XCTAssertFalse(h.socket.closed); XCTAssertEqual(h.requests, 1)
            voice.close()
        }
    }
    func testHandsFreeEndpointBargeInRetainsAdmittedSocketForBothRoutes() async {
        for route in [VoiceRoute.openaiRealtime, .geminiLive] {
<<<<<<< bf7a26e1acb49e4c5e4c21d373065aa964a22cb8
            let h = HandsFreeSessionHarness(), voice = session(h, route: route)
=======
            let h = HandsFreeSessionSocketHarness(), voice = session(h, route: route)
>>>>>>> 54d4f3ec8dbd7312ee24f0819e0c3ea76f6e4b73
            voice.requiresSessionAdmission = true
            voice.warm(); await settle(h)
            h.receive?(route == .openaiRealtime ? "{\"type\":\"session.updated\"}" : "{\"setupComplete\":{}}")
            let id = String(repeating: "a", count: 32)
            voice.openSpeechSession(id: id, route: route.rawValue) { XCTAssertTrue($0) }
            var endpoint = HandsFreeInput()
            let speech = PCMFrame(samples: Array(repeating: 0.1, count: 2400), sampleRate: 24000, timestamp: 0)
            XCTAssertTrue(endpoint.accept(speech, operation: 1).started)
            voice.begin(operation: 1); voice.liveFrame(speech, operation: 1)
            var final: Utterance?
            for n in 1...7 {
                let silence = PCMFrame(samples: Array(repeating: 0, count: 2400), sampleRate: 24000, timestamp: Double(n) / 10)
                voice.liveFrame(silence, operation: 1)
                if let u = endpoint.accept(silence, operation: 1).utterance { final = u }
            }
            voice.submit(try! XCTUnwrap(final))
            let incarnation = voice.incarnation
            voice.interrupt()
            XCTAssertEqual(voice.incarnation, incarnation)
            XCTAssertEqual(voice.admittedSession, id)
            XCTAssertFalse(h.socket.closed)
            voice.begin(operation: 2)
            h.receive?(route == .openaiRealtime ? "{\"type\":\"response.done\"}" : "{\"serverContent\":{\"interrupted\":true}}")
            voice.liveFrame(speech, operation: 2)
            XCTAssertEqual(h.requests, 1)
            voice.close()
        }
    }
}
