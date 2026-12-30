import AppKit
import AVFoundation
import SoftmaxCore
import XCTest
@testable import Softmax

@MainActor final class LiveStreamFailureTests: XCTestCase {
    private final class Companion: LiveStreamCompanion {
        var failControl = true
        var packet: LiveStreamAudio?
        func receiveAudio() -> LiveStreamAudio? { defer { packet = nil }; return packet }
        func sendAudio(_ packet: LiveStreamAudio) {}
        func control(_ id: String) throws { if failControl { throw LiveStreamError.unavailable } }
        func end() {}
    }
    private final class Frames {
        var fail = false
        var successes = 0
        let png: Data
        init() throws {
            let bitmap = try XCTUnwrap(NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: 2, pixelsHigh: 2,
                bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
                colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0))
            png = try XCTUnwrap(bitmap.representation(using: .png, properties: [:]))
        }
        func load(_ url: URL, _ policy: DisplayURLPolicy) throws -> Data {
            if fail { throw URLError(.notConnectedToInternet) }
            successes += 1
            return png
        }
    }
    private func eventually(_ condition: () -> Bool, file: StaticString = #filePath, line: UInt = #line) async throws {
        for _ in 0..<100 {
            if condition() { return }
            try await Task.sleep(for: .milliseconds(10))
        }
        XCTFail("Session did not reach expected state", file: file, line: line)
    }
    func testSuccessfulFramesPreserveIndependentFailuresAndOnlyOwnRetriesClearThem() async throws {
        let frames = try Frames()
        let companion = Companion()
        var grant = false
        var failAudio = true
        let source = LiveStreamSurface(id: "room", title: "Room", frameURL: URL(string: "https://example.com/frame.png")!,
            controls: [.init(id: "left", label: "Pan left")], twoWayAudio: true)
        let session = LiveStreamSession(source: source, policy: .standard(), companion: companion,
            permission: { grant }, load: { try frames.load($0, $1) }, startAudio: { engine in
                if failAudio { throw LiveStreamError.unavailable }
                let format = try XCTUnwrap(AVAudioFormat(standardFormatWithSampleRate: 48000, channels: 1))
                if !engine.isInManualRenderingMode {
                    try engine.enableManualRenderingMode(.offline, format: format, maximumFrameCount: 2048)
                }
                try engine.start()
            }, captureInput: { engine in
                let node = AVAudioMixerNode()
                engine.attach(node)
                engine.connect(node, to: engine.mainMixerNode,
                    format: AVAudioFormat(standardFormatWithSampleRate: 48000, channels: 1))
                return node
            })
        defer { session.end() }
        session.setTalking(true)
        try await eventually { !session.requestingMic }
        XCTAssertEqual(session.microphoneFailure, "Microphone permission denied")
        session.setMuted(false)
        companion.packet = LiveStreamAudio(samples: [0, 0, 0], sampleRate: 48000)
        session.receivePacket()
        session.control("left")
        XCTAssertEqual(session.audioFailure, "Room audio unavailable")
        XCTAssertEqual(session.controlFailure, "Room control unavailable")
        session.start()
        try await eventually { frames.successes >= 2 }
        XCTAssertNotNil(session.image)
        XCTAssertEqual(session.failures, ["Microphone permission denied", "Room audio unavailable", "Room control unavailable"])

        frames.fail = true
        try await eventually { session.videoFailure != nil }
        frames.fail = false
        try await eventually { session.videoFailure == nil }
        XCTAssertEqual(session.failures.count, 3, "Video recovery must clear only video")
        // Turning the mic off or muting is not a successful retry.
        session.setTalking(false); session.setMuted(true)
        XCTAssertEqual(session.failures.count, 3)
        companion.failControl = false
        session.control("left")
        XCTAssertNil(session.controlFailure)
        XCTAssertNotNil(session.audioFailure)
        XCTAssertNotNil(session.microphoneFailure)
        grant = true
        session.setTalking(true)
        try await eventually { !session.requestingMic }
        XCTAssertEqual(session.microphoneFailure, "Microphone unavailable")
        let before = frames.successes
        try await eventually { frames.successes > before }
        XCTAssertEqual(session.microphoneFailure, "Microphone unavailable")
        failAudio = false
        session.setMuted(false)
        companion.packet = LiveStreamAudio(samples: [0, 0, 0], sampleRate: 48000)
        session.receivePacket()
        XCTAssertNil(session.audioFailure)
        XCTAssertNotNil(session.microphoneFailure)
        session.setTalking(true)
        try await eventually { !session.requestingMic }
        XCTAssertTrue(session.micActive)
        XCTAssertNil(session.microphoneFailure)
        XCTAssertTrue(session.failures.isEmpty)

        // Repopulate every slot and prove teardown clears all, including after queued work.
        session.setTalking(false)
        grant = false; failAudio = true; companion.failControl = true; frames.fail = true
        session.setTalking(true)
        try await eventually { !session.requestingMic }
        companion.packet = LiveStreamAudio(samples: [0, 0, 0], sampleRate: 48000)
        session.receivePacket(); session.control("left")
        try await eventually { session.videoFailure != nil }
        XCTAssertEqual(session.failures.count, 4)
        session.end()
        frames.fail = false
        try await Task.sleep(for: .milliseconds(150))
        XCTAssertTrue(session.failures.isEmpty)
        XCTAssertNil(session.failure)
        XCTAssertNil(session.image)
        XCTAssertFalse(session.micActive)
    }
}
