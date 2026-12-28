import XCTest
import FaceMac
#if canImport(FoundationNetworking)
import FoundationNetworking
#endif
@testable import SoftmaxCore

@MainActor private final class PathSockets {
    var sockets: [FakeSocket] = []
    var receive: (@MainActor (String) -> Void)?
    func make(_ request: URLRequest, _ receive: @escaping @MainActor (String) -> Void,
              _ disconnected: @escaping @MainActor () -> Void) -> any RealtimeSocket {
        let socket = FakeSocket()
        sockets.append(socket); self.receive = receive
        return socket
    }
}

@MainActor final class VoiceNetworkPathTests: XCTestCase, @unchecked Sendable {
    private func path(_ interface: String = "en0", gateway: String = "192.0.2.1") -> VoiceNetworkPath {
        .init(satisfied: true, interfaces: [interface], gateways: [gateway])
    }
    private func session(_ sockets: PathSockets) -> RealtimeVoiceSession {
        let tokens = FakeTokens(result: .success(.init(route: .openaiRealtime, token: "test",
            expiresAt: Date().addingTimeInterval(100), model: "test")))
        return RealtimeVoiceSession(manager: .init(preferred: .openaiRealtime, tokens: tokens), sockets: sockets.make)
    }
    private func ready(_ sockets: PathSockets, count: Int) async {
        for _ in 0..<1000 where sockets.sockets.count < count { await Task.yield() }
        XCTAssertEqual(sockets.sockets.count, count)
        sockets.receive?(#"{"type":"session.updated"}"#)
    }

    func testIdleWarmSocketReplacedOnlyOnChangedWorkingReport() async {
        let sockets = PathSockets(), mic = FakeMic()
        let voice = session(sockets)
        let warm = WarmEarsController(microphone: mic, now: { 0 },
            connect: { voice.warm() }, disconnect: { _ in voice.close() })
        voice.onReady = { warm.connected() }
        defer { warm.close(); voice.close() }
        func report(_ path: VoiceNetworkPath) {
            if voice.pathChanged(path, microphoneOpen: mic.isOpen) { warm.close(); warm.userActive() }
        }
        warm.userActive(); await ready(sockets, count: 1)
        XCTAssertEqual(warm.state, .warm)
        report(path()); report(path())
        XCTAssertFalse(sockets.sockets[0].closed)
        XCTAssertEqual(sockets.sockets.count, 1)
        report(path("en1")); await ready(sockets, count: 2)
        XCTAssertTrue(sockets.sockets[0].closed)
        XCTAssertFalse(sockets.sockets[1].closed)
        XCTAssertEqual(warm.state, .warm)
        report(path("en1")); XCTAssertEqual(sockets.sockets.count, 2)
        report(path("en1", gateway: "192.0.2.2")); await ready(sockets, count: 3)
        XCTAssertTrue(sockets.sockets[1].closed)
        XCTAssertFalse(sockets.sockets[2].closed)
    }

    func testHeldKeyActiveTurnAndCommittedTranscriptionAreNotRetired() async {
        let sockets = PathSockets(), voice = session(sockets)
        defer { voice.close() }
        voice.transcriptionOnly = true
        voice.warm(); await ready(sockets, count: 1)
        XCTAssertFalse(voice.pathChanged(path(), microphoneOpen: false))
        XCTAssertFalse(voice.pathChanged(path("en1"), microphoneOpen: true))
        XCTAssertFalse(sockets.sockets[0].closed)
        voice.begin(operation: 1)
        XCTAssertFalse(voice.pathChanged(path("en2"), microphoneOpen: false))
        voice.submit(Utterance(operationID: 1,
            frames: [PCMFrame(samples: Array(repeating: 0.25, count: 7200), sampleRate: 24_000, timestamp: 0)],
            startedAt: 0, endedAt: 0.3))
        XCTAssertTrue(sockets.sockets[0].types.contains("input_audio_buffer.commit"))
        XCTAssertTrue(voice.isTurnActive)
        XCTAssertFalse(voice.pathChanged(path("en3"), microphoneOpen: false))
        XCTAssertFalse(sockets.sockets[0].closed)
        XCTAssertEqual(sockets.sockets.count, 1)
    }

    func testReportOrderAndOfflineTransitionsDoNotCountAsWorkingPathChanges() {
        let voice = session(PathSockets())
        defer { voice.close() }
        let first = VoiceNetworkPath(satisfied: true, interfaces: ["en0", "utun0"], gateways: ["a", "b"])
        let reordered = VoiceNetworkPath(satisfied: true, interfaces: ["utun0", "en0"], gateways: ["b", "a"])
        XCTAssertFalse(voice.pathChanged(first, microphoneOpen: false))
        XCTAssertFalse(voice.pathChanged(reordered, microphoneOpen: false))
        XCTAssertFalse(voice.pathChanged(.init(satisfied: false, interfaces: [], gateways: []), microphoneOpen: false))
        XCTAssertFalse(voice.pathChanged(path(), microphoneOpen: false))
    }
}
