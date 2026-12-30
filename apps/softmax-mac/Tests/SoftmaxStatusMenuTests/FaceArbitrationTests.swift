import XCTest
import FaceMac
import SoftmaxCore
@testable import Softmax

@MainActor
final class FaceArbitrationTests: XCTestCase {
    func testLosingTheLeaseQuietsTheFaceAndWinningItBackRestoresIt() {
        let model = ShellModel(testing: true)
        let face = FacePanelController(shell: model)
        XCTAssertEqual(face.panel.contentView?.isHidden, false)

        model.faceHost.setElsewhere(true)
        XCTAssertEqual(face.panel.contentView?.isHidden, true)
        XCTAssertTrue(face.panel.ignoresMouseEvents)
        XCTAssertTrue(model.ptt.suppressed)
        XCTAssertFalse(model.faceHost.hubConversation.speaks())

        model.faceHost.setElsewhere(false)
        XCTAssertEqual(face.panel.contentView?.isHidden, false)
        XCTAssertFalse(model.ptt.suppressed)
        XCTAssertFalse(face.panel.ignoresMouseEvents)
    }

    func testLeaseLossStopsPlaybackAndAllowsANewReplyAfterRecovery() throws {
        let model = ShellModel(testing: true)
        let device = ArbitrationPlayback()
        let host = FaceHost(shell: model, playbackDevice: device)
        model.faceHost = host
        let frame = PCMFrame(samples: [0.1, 0.2], sampleRate: 24000, timestamp: 0)
        try host.enqueueRealtime([frame])
        XCTAssertTrue(host.speech.active)
        let stops = device.stops
        host.setElsewhere(true)
        XCTAssertFalse(host.speech.active)
        XCTAssertGreaterThan(device.stops, stops)
        XCTAssertFalse(host.hubConversation.speaks())
        host.setElsewhere(false)
        try host.enqueueRealtime([frame])
        XCTAssertTrue(host.speech.active)
        host.stopRealtime()
    }

    func testRealtimeReplyStaysSilentAfterLeaseRecoveryUntilAudioEnd() throws {
        let model = ShellModel(testing: true)
        let device = ArbitrationPlayback()
        model.replies.voice = true
        model.replies.outputMuted = false
        model.faceHost = FaceHost(shell: model, playbackDevice: device)
        let voice = AppRealtimeVoice(shell: model)
        model.realtimeVoice = voice
        defer { voice.close() }
        let frame = PCMFrame(samples: [0.1, 0.2], sampleRate: 24000, timestamp: 0)
        try voice.session.onAudio?([frame])
        XCTAssertTrue(model.faceHost.speech.active)
        let scheduled = device.scheduled
        XCTAssertGreaterThan(scheduled, 0)

        model.faceHost.setElsewhere(true)
        XCTAssertFalse(model.faceHost.speech.active)
        // No audio callback occurs between lease loss and recovery.
        model.faceHost.setElsewhere(false)
        try voice.session.onAudio?([frame])
        XCTAssertFalse(model.faceHost.speech.active, "the original reply stays text")
        XCTAssertEqual(device.scheduled, scheduled)

        voice.session.onAudioEnd?()
        try voice.session.onAudio?([frame])
        XCTAssertTrue(model.faceHost.speech.active, "a new reply may speak after recovery")
        XCTAssertGreaterThan(device.scheduled, scheduled)
        voice.session.onStopAudio?()
    }

    func testIdleLeaseLossDoesNotSilenceTheNextRealtimeReply() throws {
        let model = ShellModel(testing: true)
        model.replies.voice = true
        model.replies.outputMuted = false
        model.faceHost = FaceHost(shell: model, playbackDevice: ArbitrationPlayback())
        let voice = AppRealtimeVoice(shell: model)
        model.realtimeVoice = voice
        defer { voice.close() }
        model.faceHost.setElsewhere(true)
        model.faceHost.setElsewhere(false)
        try voice.session.onAudio?([PCMFrame(samples: [0.1], sampleRate: 24000, timestamp: 0)])
        XCTAssertTrue(model.faceHost.speech.active)
        voice.session.onStopAudio?()
    }

    func testTheBundledHubReportsTheFaceBeforeAndAfterItsPairing() async throws {
        let directory = URL(fileURLWithPath: "/tmp/hub-\(UUID().uuidString.prefix(8))")
        let executable = directory.appendingPathComponent("fake-hub")
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let hub = String(repeating: "a", count: 64)
        try Data("""
            #!/bin/sh
            echo '{"face":"quiet"}'
            echo '{"hub":"\(hub)","direct_addresses":["127.0.0.1:4242"],"invites":{}}'
            echo '{"face":"local"}'
            echo '{"face":"quiet"}'
            exec sleep 30

            """.utf8).write(to: executable)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: executable.path)
        let supervisor = CogentHubSupervisor(executable: executable, root: directory.appendingPathComponent("root"))
        defer { supervisor.stop(); try? FileManager.default.removeItem(at: directory) }
        var told: [Bool] = []
        var paired = false
        supervisor.faceElsewhere = { told.append($0) }
        supervisor.paired = { if $0 != nil { paired = true } }
        supervisor.start(device: String(repeating: "b", count: 64), face: "coglet:" + String(repeating: "c", count: 64))
        // Every start begins with a stop, which gives the face back.
        for _ in 0..<500 where told.count < 4 { try await Task.sleep(for: .milliseconds(20)) }
        XCTAssertEqual(told, [false, true, false, true])
        XCTAssertTrue(paired)

        supervisor.stop()
        XCTAssertEqual(told.last, false, "a stopped hub holds nobody quiet")
    }
}

@MainActor private final class ArbitrationPlayback: FacePlaybackDevice {
    var renderedFrames: Int64 = 0
    var stops = 0
    var scheduled = 0
    var onOutputChange: (@MainActor () -> Void)?
    func schedule(_ frame: PCMFrame, completion: @escaping @MainActor () -> Void) throws { scheduled += 1 }
    func stop() { stops += 1 }
}
