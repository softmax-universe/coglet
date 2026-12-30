import AVFoundation
import SoftmaxCore
import XCTest
@testable import Softmax

/// Real AVAudioEngine startup without a physical microphone, permission prompt, or audible output.
@MainActor final class LiveStreamAudioTests: XCTestCase {
    private final class Companion: LiveStreamCompanion {
        var packet: LiveStreamAudio? = LiveStreamAudio(samples: [0, 0, 0], sampleRate: 48000)
        func receiveAudio() -> LiveStreamAudio? { defer { packet = nil }; return packet }
        func sendAudio(_ packet: LiveStreamAudio) {}
        func control(_ id: String) throws {}
        func end() {}
    }
    private var source: LiveStreamSurface {
        LiveStreamSurface(id: "room", title: "Room", frameURL: URL(string: "https://example.com/frame.jpg")!,
                          twoWayAudio: true)
    }
    private func offlineStart(_ engine: AVAudioEngine) throws {
        // Assert BEFORE manual rendering creates an output graph: catches an early/empty start.
        XCTAssertTrue(engine.attachedNodes.contains { $0 is AVAudioMixerNode })
        let mixer = engine.mainMixerNode
        XCTAssertFalse(engine.inputConnectionPoints(for: mixer, inputBus: 0).isEmpty)
        let format = try XCTUnwrap(AVAudioFormat(standardFormatWithSampleRate: 48000, channels: 1))
        try engine.enableManualRenderingMode(.offline, format: format, maximumFrameCount: 2048)
        try engine.start()
        XCTAssertTrue(engine.isRunning)
    }
    private func syntheticInput(_ engine: AVAudioEngine) throws -> AVAudioNode {
        let input = AVAudioMixerNode()
        engine.attach(input)
        let format = try XCTUnwrap(AVAudioFormat(standardFormatWithSampleRate: 48000, channels: 1))
        engine.connect(input, to: engine.mainMixerNode, format: format)
        return input
    }
    func testFirstIncomingPacketConfiguresGraphBeforeNativeStartAndEnds() throws {
        var starts = 0
        weak var retainedEngine: AVAudioEngine?
        let session = LiveStreamSession(source: source, policy: .standard(), companion: Companion(),
            startAudio: { engine in
                starts += 1; retainedEngine = engine
                try self.offlineStart(engine)
            })
        session.setMuted(false)
        session.receivePacket()
        XCTAssertEqual(starts, 1)
        XCTAssertNil(session.failure)
        XCTAssertEqual(retainedEngine?.isRunning, true)
        XCTAssertFalse(session.micActive)
        session.end()
        XCTAssertNil(retainedEngine)
    }
    func testFirstGrantedTalkConfiguresCaptureBeforeNativeStartAndStops() async {
        var starts = 0
        var configured = false
        weak var retainedEngine: AVAudioEngine?
        let session = LiveStreamSession(source: source, policy: .standard(), companion: Companion(),
            permission: { true }, startAudio: { engine in
                XCTAssertTrue(configured)
                starts += 1; retainedEngine = engine
                try self.offlineStart(engine)
            }, captureInput: { engine in
                configured = true
                return try self.syntheticInput(engine)
            })
        session.setTalking(true)
        for _ in 0..<100 where session.requestingMic { await Task.yield() }
        XCTAssertEqual(starts, 1)
        XCTAssertNil(session.failure)
        XCTAssertTrue(session.micActive)
        XCTAssertEqual(retainedEngine?.isRunning, true)
        session.setTalking(false)
        XCTAssertFalse(session.micActive)
        XCTAssertNil(retainedEngine)
        session.end()
    }
    func testStartupFailureReleasesPlaybackAndCaptureGraphs() async {
        for capture in [false, true] {
            weak var retainedEngine: AVAudioEngine?
            var starts = 0
            let session = LiveStreamSession(source: source, policy: .standard(), companion: Companion(),
                permission: { true }, startAudio: { engine in
                    starts += 1; retainedEngine = engine
                    throw LiveStreamError.unavailable
                }, captureInput: { try self.syntheticInput($0) })
            if capture {
                session.setTalking(true)
                for _ in 0..<100 where session.requestingMic { await Task.yield() }
            } else {
                session.setMuted(false)
                session.receivePacket()
            }
            XCTAssertEqual(starts, 1)
            XCTAssertNotNil(session.failure)
            XCTAssertFalse(session.micActive)
            XCTAssertNil(retainedEngine)
            session.end()
        }
    }
}
