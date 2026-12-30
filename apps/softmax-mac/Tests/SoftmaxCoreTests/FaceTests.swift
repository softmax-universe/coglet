import XCTest
import FaceMac
@testable import SoftmaxCore

final class FaceTests: XCTestCase, @unchecked Sendable {
    @MainActor
    func testBargeInSilencesSinkWithin100MSAndFencesLateFrames() async throws {
        let device = FakeFacePlayback()
        let sink = FaceSpeechSink(device: device)
        let token = sink.begin()
        try sink.enqueue(PCMFrame(samples: [0.5, -0.5], sampleRate: 16000, timestamp: 0), token: token)
        device.renderedFrames = 1
        sink.tick()
        XCTAssertEqual(sink.level, 0.5)
        let clock = TestClock()
        device.onStop = { clock.time += 0.004 }
        let keys = FaceTestKeys(); let audio = FaceTestAudio()
        let ptt = PushToTalk(keys: keys, audio: audio, now: { clock.time })
        let session = FacePlaybackSession(ptt: ptt, speech: sink)
        ptt.permissions = .init(microphone: .granted, inputMonitoring: .granted)
        ptt.start(); ptt.setState(.speaking)
        ptt.stopPlayback = { session.stop() }
        let before = clock.time
        keys.send(.press)
        XCTAssertLessThanOrEqual(clock.time - before, 0.100)
        XCTAssertFalse(device.playing)
        XCTAssertEqual(sink.level, 0)
        XCTAssertThrowsError(try sink.enqueue(PCMFrame(samples: [1], sampleRate: 16000, timestamp: 0), token: token))
        device.completions.first?()
        XCTAssertEqual(ptt.state, .listening)
        XCTAssertFalse(sink.active)
        ptt.shutdown()
    }

    @MainActor
    func testPlaybackSessionReplacementAndLateCompletionCannotStopNewAudioOrCapture() async throws {
        let keys = FaceTestKeys(); let audio = FaceTestAudio(); let device = FakeFacePlayback()
        let ptt = PushToTalk(keys: keys, audio: audio)
        ptt.permissions = .init(microphone: .granted, inputMonitoring: .granted)
        ptt.start()
        let sink = FaceSpeechSink(device: device)
        let session = FacePlaybackSession(ptt: ptt, speech: sink)
        ptt.stopPlayback = { session.stop() }
        let first = session.begin()
        let pcm = PCMFrame(samples: [0.5, -0.5], sampleRate: 16000, timestamp: 0)
        try sink.enqueue(pcm, token: first)
        let oldCompletion = device.completions[0]
        let replacement = session.begin()
        try sink.enqueue(pcm, token: replacement)
        oldCompletion()
        XCTAssertTrue(sink.active)
        XCTAssertTrue(device.playing)
        XCTAssertEqual(ptt.state, .speaking)
        try sink.finish(token: replacement)
        XCTAssertTrue(sink.active, "finish waits for actual playback")
        keys.send(.press)
        XCTAssertFalse(device.playing)
        XCTAssertFalse(sink.active)
        device.completions.last?()
        XCTAssertEqual(ptt.state, .listening)
        XCTAssertThrowsError(try sink.enqueue(pcm, token: replacement))
        ptt.shutdown()
    }

    @MainActor
    func testFinishAfterRenderAndPCMValidation() async throws {
        let device = FakeFacePlayback(); let sink = FaceSpeechSink(device: device)
        let token = sink.begin()
        XCTAssertThrowsError(try sink.enqueue(PCMFrame(samples: [.nan], sampleRate: 16000, timestamp: 0), token: token))
        try sink.enqueue(PCMFrame(samples: [0.25, -0.25], sampleRate: 16000, timestamp: 0), token: token)
        var finished = false
        sink.onFinish = { cancelled in XCTAssertFalse(cancelled); finished = true }
        try sink.finish(token: token)
        XCTAssertFalse(finished)
        device.renderedFrames = 2; device.completions[0]()
        XCTAssertTrue(finished); XCTAssertFalse(sink.active); XCTAssertEqual(sink.level, 0)
    }

    @MainActor
    func testOutputDeviceChangeCancelsPlaybackAndAllowsTheNextReply() async throws {
        let device = FakeFacePlayback()
        // Through the app's wrapper, which must forward the report.
        let sink = FaceSpeechSink(device: ObservedFacePlayback(device: device))
        var outcomes: [Bool] = []
        var changes = 0
        sink.onFinish = { outcomes.append($0) }
        sink.onChange = { changes += 1 }
        let report = try XCTUnwrap(device.onOutputChange)
        report()
        XCTAssertEqual(changes, 0, "an idle change does nothing visible")
        XCTAssertEqual(outcomes, [])

        let pcm = PCMFrame(samples: [0.5, -0.5], sampleRate: 16000, timestamp: 0)
        let token = sink.begin()
        try sink.enqueue(pcm, token: token)
        try sink.enqueue(pcm, token: token)
        try sink.finish(token: token)
        XCTAssertTrue(sink.active)
        report()
        XCTAssertFalse(sink.active)
        XCTAssertFalse(device.playing)
        XCTAssertEqual(outcomes, [true])
        XCTAssertEqual(sink.lostToken, token)
        report()
        device.completions.forEach { $0() }
        XCTAssertEqual(outcomes, [true])
        XCTAssertThrowsError(try sink.enqueue(pcm, token: token))

        let next = sink.begin()
        try sink.enqueue(pcm, token: next)
        try sink.finish(token: next)
        XCTAssertTrue(sink.active)
        device.completions.last?()
        XCTAssertFalse(sink.active)
        XCTAssertEqual(outcomes, [true, false])
    }

    @MainActor
    func testExpressionsExpireResetAndRejectInvalidArguments() async throws {
        var time = 10.0
        let driver = LocalFaceDriver(now: { time })
        for expression in FaceExpression.allCases {
            try driver.setExpression(expression.rawValue, intensity: 1000, durationMS: 100)
            XCTAssertEqual(driver.expression, expression)
            XCTAssertEqual(driver.intensity, 1)
        }
        time = 10.05
        try driver.setExpression("happy", intensity: 500, durationMS: 200)
        time = 10.11; driver.tick()
        XCTAssertEqual(driver.expression, .happy, "old expiry cannot erase replacement")
        XCTAssertEqual(driver.intensity, 0.5)
        time = 10.26; driver.tick()
        XCTAssertEqual(driver.expression, .neutral)
        XCTAssertEqual(driver.intensity, 0)
        try driver.setExpression("unknown", intensity: 1000, durationMS: 1)
        XCTAssertEqual(driver.expression, .neutral)
        XCTAssertThrowsError(try driver.setExpression(String(repeating: "x", count: 65), intensity: 1000, durationMS: 1))
        XCTAssertThrowsError(try driver.setExpression("happy", intensity: -1, durationMS: 1))
        XCTAssertThrowsError(try driver.setExpression("happy", intensity: 1, durationMS: 60001))
        try driver.setExpression("happy", intensity: 999, durationMS: 0)
        XCTAssertEqual(driver.expression, .neutral)
        driver.setState(.listening(level: 0.8))
        driver.reset()
        XCTAssertEqual(driver.state, .idle)
    }
}
