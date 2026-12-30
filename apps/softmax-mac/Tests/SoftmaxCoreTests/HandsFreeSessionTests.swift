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
@MainActor private final class SessionSocketHarness {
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
    private func session(_ h: SessionSocketHarness, route: VoiceRoute) -> RealtimeVoiceSession {
        RealtimeVoiceSession(manager: RealtimeSessionManager(preferred: route, tokens: HandsFreeTokens(route: route)), sockets: h.make)
    }
    private func settle(_ h: SessionSocketHarness) async {
        for _ in 0..<1000 { if h.receive != nil { return }; await Task.yield() }
        XCTFail("socket did not start")
    }
    func testHandsFreeEndpointBargeInRetainsAdmittedSocketForBothRoutes() async {
        for route in [VoiceRoute.openaiRealtime, .geminiLive] {
            let h = SessionSocketHarness(), voice = session(h, route: route)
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
