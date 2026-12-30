import XCTest
@testable import SoftmaxCore
import FaceMac

@MainActor
final class PushToTalkTests: XCTestCase, @unchecked Sendable {
    func testHandsFreeShortcutAndTalkButtonMuteWithoutOpeningPTTCapture() {
        let (ptt, keys, audio, _) = fixture()
        defer { ptt.shutdown() }
        var stops = 0
        ptt.consumeKeyPress = { stops += 1; return true }
        keys.send(.press); keys.send(.release)
        ptt.toggleUICapture()
        XCTAssertEqual(stops, 2)
        XCTAssertEqual(audio.starts, 0)
        XCTAssertEqual(ptt.state, .idle)
    }
    func testEmptyAudioIsDiscarded() async {
        let keys = FakeKeys(); let audio = FakeAudio(); audio.result = []
        var time = 10.0
        let ptt = PushToTalk(keys: keys, audio: audio, now: { time })
        ptt.permissions = .init(microphone: .granted, inputMonitoring: .granted)
        ptt.start(); keys.send(.press); time = 11; keys.send(.release)
        XCTAssertEqual(ptt.state, .idle)
    }
    func testLongPressWithoutSamplesFailsAndNextPressRecords() async {
        for empty in [[], [PCMFrame(samples: [], sampleRate: 16000, timestamp: 10)]] {
            let (ptt, keys, audio, clock) = fixture()
            defer { ptt.shutdown() }
            let recorded = audio.result
            audio.result = empty
            keys.send(.press); clock.time = 12; keys.send(.release)
            XCTAssertEqual(ptt.state, .error)
            XCTAssertEqual(audio.discards, 1)
            audio.result = recorded
            clock.time = 10; keys.send(.press)
            XCTAssertEqual(ptt.state, .listening)
            clock.time = 13; keys.send(.release)
            XCTAssertEqual(ptt.state, .thinking)
            XCTAssertEqual(audio.discards, 1)
        }
    }
    func testShortPressWithoutSamplesStaysQuiet() async {
        let (ptt, keys, audio, clock) = fixture()
        defer { ptt.shutdown() }
        audio.result = []
        keys.send(.press); clock.time = 11.999; keys.send(.release)
        XCTAssertEqual(ptt.state, .idle)
        XCTAssertEqual(audio.discards, 0)
    }
    func testLongSilenceIsStillAnUtterance() async {
        let (ptt, keys, audio, clock) = fixture()
        defer { ptt.shutdown() }
        audio.result = [PCMFrame(samples: [0, 0], sampleRate: 16000, timestamp: 10)]
        keys.send(.press); clock.time = 20; keys.send(.release)
        XCTAssertEqual(ptt.state, .thinking)
        XCTAssertEqual(audio.discards, 0)
    }
    func testToggleIgnoresReleaseAndRepeat() async {
        let (ptt, keys, audio, clock) = fixture()
        ptt.mode = .toggle
        keys.send(.press); keys.send(.press)
        XCTAssertEqual(audio.starts, 1)
        clock.time = 11; keys.send(.release)
        XCTAssertEqual(ptt.state, .listening)
        keys.send(.press)
        XCTAssertEqual(ptt.state, .thinking)
        XCTAssertEqual(audio.stops, 1)
        ptt.shutdown()
    }
    func testShortPressAndBoundary() async {
        let (ptt, keys, audio, clock) = fixture()
        keys.send(.press); clock.time = 10.249; keys.send(.release)
        XCTAssertEqual(ptt.state, .idle)
        clock.time = 10; keys.send(.press); clock.time = 10.25; keys.send(.release)
        XCTAssertEqual(ptt.state, .thinking)
        XCTAssertEqual(audio.stops, 2)
    }
    func testMaxLengthCapAndLateRelease() async {
        let (ptt, keys, audio, clock) = fixture()
        var events = ptt.speechInput.makeAsyncIterator()
        audio.result = [PCMFrame(samples: [1, 2, 3, 4], sampleRate: 2, timestamp: 129)]
        keys.send(.press); clock.time = 135; ptt.tick()
        XCTAssertEqual(ptt.elapsed, 120)
        XCTAssertEqual(ptt.state, .thinking)
        guard case .utterance(let value) = await events.next() else { return XCTFail() }
        XCTAssertEqual(value.endedAt, 130)
        XCTAssertEqual(value.frames.first?.samples, [1, 2])
        keys.send(.press); keys.send(.release)
        XCTAssertEqual(audio.starts, 1)
        XCTAssertEqual(audio.stops, 1)
    }
    func testBargeInStopsPlaybackBeforeCapture() async {
        let (ptt, keys, _, _) = fixture()
        var stopped = false
        ptt.stopPlayback = { stopped = true }
        ptt.setState(.speaking)
        var events = ptt.speechInput.makeAsyncIterator()
        keys.send(.press)
        XCTAssertTrue(stopped)
        let event = await events.next()
        XCTAssertEqual(event, .bargeIn(timestamp: 10))
        XCTAssertEqual(ptt.state, .listening)
        ptt.shutdown()
    }
    func testDeniedPermissionsRouteWithoutCapture() async {
        let (ptt, keys, audio, _) = fixture()
        var routes = 0
        ptt.routeToPermissions = { routes += 1 }
        ptt.permissions = .init(microphone: .denied, inputMonitoring: .granted)
        keys.send(.press)
        XCTAssertEqual(routes, 1); XCTAssertEqual(audio.starts, 0)
        keys.send(.release)
        ptt.permissions = .init(microphone: .granted, inputMonitoring: .notGranted)
        keys.send(.press)
        XCTAssertEqual(routes, 2); XCTAssertEqual(audio.starts, 0)
    }
    func testKeyTapDeniedAndRevocationCancel() async {
        let (ptt, keys, audio, _) = fixture()
        var routes = 0
        ptt.routeToPermissions = { routes += 1 }
        keys.send(.press); keys.send(.permissionDenied)
        XCTAssertEqual(routes, 1); XCTAssertEqual(audio.stops, 1)
        XCTAssertEqual(ptt.state, .idle)
        keys.send(.press); XCTAssertEqual(audio.starts, 1)
        keys.allowed = false; ptt.start()
        XCTAssertEqual(routes, 2)
    }
    func testRefusedAutomaticStartOpensNothingAndTalkStillWorks() async {
        let keys = FakeKeys(); let audio = FakeAudio(); let clock = FakeClock()
        keys.allowed = false
        let ptt = PushToTalk(keys: keys, audio: audio, now: { clock.time })
        defer { ptt.shutdown() }
        var routes = 0, live: [Double] = []
        ptt.routeToPermissions = { routes += 1 }
        ptt.onLiveFrame = { frame, _ in live.append(frame.timestamp) }
        ptt.permissions = .init(microphone: .granted, inputMonitoring: .notGranted)
        ptt.start(routingIfRefused: false)
        XCTAssertEqual(routes, 0)
        ptt.toggleUICapture()
        XCTAssertEqual(ptt.state, .listening)
        audio.live.yield(PCMFrame(samples: [0.2], sampleRate: 24_000, timestamp: 10.01))
        for _ in 0..<50 where live.isEmpty { await Task.yield() }
        XCTAssertEqual(live, [10.01], "the quiet start still forwards live frames")
        clock.time = 11; ptt.toggleUICapture()
        XCTAssertEqual(ptt.state, .thinking)
        XCTAssertEqual(routes, 0)
        ptt.permissions = .init(microphone: .denied, inputMonitoring: .notGranted)
        ptt.toggleUICapture()
        XCTAssertEqual(routes, 1, "Talk without the microphone still leads to Permissions")
        keys.send(.permissionDenied)
        XCTAssertEqual(routes, 2, "a refused key tap still leads to Permissions")
    }
    func testPermissionLossAndShutdownDiscard() async {
        let (ptt, keys, audio, _) = fixture()
        keys.send(.press)
        ptt.permissions = .init(microphone: .denied, inputMonitoring: .granted)
        XCTAssertEqual(audio.stops, 1); XCTAssertEqual(ptt.state, .idle)
        ptt.permissions = .init(microphone: .granted, inputMonitoring: .granted)
        keys.send(.press); ptt.shutdown(); keys.send(.release)
        XCTAssertEqual(audio.stops, 2); XCTAssertEqual(ptt.state, .idle)
    }
    func testListeningSurfaceShowsBeforeCaptureStartsAndFailureStaysSynchronous() async {
        let (ptt, keys, audio, _) = fixture()
        var order: [String] = []
        ptt.willStartCapture = { order.append("show:\(audio.starts)") }
        ptt.onMilestone = { order.append("\($0)") }
        keys.send(.press)
        XCTAssertEqual(order.first, "keyDown")
        XCTAssertEqual(order[1], "show:0")   // before AVAudioEngine.start()
        XCTAssertEqual(ptt.state, .listening)
        keys.send(.cancelled)
        audio.fail = true; keys.send(.release); keys.send(.press)
        XCTAssertEqual(ptt.state, .error)
    }
    func testCaptureFailureAndCancellation() async {
        let (ptt, keys, audio, _) = fixture()
        audio.fail = true; keys.send(.press)
        XCTAssertEqual(ptt.state, .error)
        keys.send(.release); audio.fail = false; keys.send(.press)
        keys.send(.cancelled)
        XCTAssertEqual(ptt.state, .idle); XCTAssertEqual(audio.stops, 2)
    }
    func testLiveFramesForwardOnlyWhileHeldAndFenceStaleFramesWithMilestones() async {
        let (ptt, keys, audio, clock) = fixture()
        var live: [(Double, UInt64)] = [], marks: [TurnTimingRecorder.Milestone] = []
        ptt.onLiveFrame = { live.append(($0.timestamp, $1)) }
        ptt.onMilestone = { marks.append($0) }
        // Left in the bounded stream by an earlier capture; no consumer drained it.
        audio.live.yield(PCMFrame(samples: [0.1], sampleRate: 24_000, timestamp: 9))
        for _ in 0..<5 { await Task.yield() }
        clock.time = 10; keys.send(.press)
        audio.live.yield(PCMFrame(samples: [0.1], sampleRate: 24_000, timestamp: 9.5))  // stale
        audio.live.yield(PCMFrame(samples: [0.2], sampleRate: 24_000, timestamp: 10.01))
        audio.live.yield(PCMFrame(samples: [0.3], sampleRate: 24_000, timestamp: 10.02))
        for _ in 0..<50 where live.count < 2 { await Task.yield() }
        XCTAssertEqual(live.map(\.0), [10.01, 10.02])
        XCTAssertEqual(live.map(\.1), [ptt.operationID, ptt.operationID])
        clock.time = 11; keys.send(.release)
        audio.live.yield(PCMFrame(samples: [0.4], sampleRate: 24_000, timestamp: 11.0)) // after key-up
        for _ in 0..<20 { await Task.yield() }
        XCTAssertEqual(live.count, 2, "frames after release belong to the authoritative drain only")
        XCTAssertEqual(marks, [.keyDown, .captureStart, .keyUp])
        ptt.shutdown()
    }
    func testSingleOptionTapToggleResumesLiveFramesAfterGestureWindow() async {
        for tapDuration in [0.150, 0.200, 0.249] {
            let (ptt, keys, audio, clock) = fixture()
            defer { ptt.shutdown() }
            ptt.mode = .toggle
            var gesture = OptionDoubleTap()
            var live: [Double] = []
            ptt.onLiveFrame = { frame, _ in live.append(frame.timestamp) }
            _ = gesture.receive(code: 61, down: true, clean: true, at: clock.time)
            keys.allowsLiveFrames = !gesture.provisional(at: clock.time)
            keys.send(.press)
            clock.time += tapDuration
            _ = gesture.receive(code: 61, down: false, clean: true, at: clock.time)
            keys.send(.release)
            let releaseTime = clock.time
            for offset in [0.01, 0.34, 0.36, 0.60] {
                clock.time = releaseTime + offset
                keys.allowsLiveFrames = !gesture.provisional(at: clock.time)
                audio.live.yield(PCMFrame(samples: [0.2], sampleRate: 24_000, timestamp: clock.time))
                for _ in 0..<50 { await Task.yield() }
            }
            XCTAssertEqual(live, [releaseTime + 0.36, releaseTime + 0.60],
                           "single toggle tap must forward after recognition, not provisional frames")
            XCTAssertEqual(ptt.state, .listening)
            XCTAssertEqual(audio.starts, 1)
            XCTAssertEqual(audio.stops, 0)
            ptt.cancel()
            // A later ordinary capture must not inherit the deadline exemption.
            clock.time += 1; keys.allowsLiveFrames = true; keys.send(.press)
            clock.time += 0.6
            audio.live.yield(PCMFrame(samples: [0.2], sampleRate: 24_000, timestamp: clock.time))
            for _ in 0..<50 { await Task.yield() }
            XCTAssertEqual(live.count, 2)
        }
    }
    func testExistingToggleCaptureIsDiscardedByProvisionalHideStop() async {
        let (ptt, keys, audio, clock) = fixture()
        ptt.mode = .toggle
        keys.send(.press); keys.send(.release)
        clock.time = 12
        keys.allowsLiveFrames = false; keys.send(.press)
        keys.send(.release); ptt.tick()
        XCTAssertEqual(ptt.state, .listening)
        XCTAssertEqual(audio.stops, 0, "first hide tap must not submit accumulated audio")
        // GlobalTalkKey cancels at secondPress, before hide on second release.
        keys.send(.cancelled)
        keys.allowsLiveFrames = true; clock.time = 13; ptt.tick()
        XCTAssertEqual(ptt.state, .idle)
        XCTAssertEqual(audio.stops, 1)
        // The next ordinary utterance is the stream's first, proving none escaped.
        audio.result = [PCMFrame(samples: [0.5], sampleRate: 16000, timestamp: 13)]
        keys.send(.press); keys.send(.release); clock.time = 14; keys.send(.press)
        var events = ptt.speechInput.makeAsyncIterator()
        guard case .utterance(let utterance) = await events.next() else { return XCTFail() }
        XCTAssertEqual(utterance.startedAt, 13)
        ptt.shutdown()
    }
    func testSingleProvisionalToggleStopCommitsAtOriginalTimestamp() async {
        for duration in [0.150, 0.200, 0.249] {
            let (ptt, keys, audio, clock) = fixture()
            defer { ptt.shutdown() }
            ptt.mode = .toggle; keys.send(.press); keys.send(.release)
            clock.time = 12; keys.allowsLiveFrames = false; keys.send(.press)
            clock.time += duration; keys.send(.release); ptt.tick()
            XCTAssertEqual(audio.stops, 0)
            clock.time += 0.351; keys.allowsLiveFrames = true; ptt.tick()
            XCTAssertEqual(ptt.state, .thinking)
            XCTAssertEqual(audio.stops, 1)
            var events = ptt.speechInput.makeAsyncIterator()
            guard case .utterance(let utterance) = await events.next() else { return XCTFail() }
            XCTAssertEqual(utterance.endedAt, 12, "recognition delay must not extend audio")
        }
    }
    func testUICaptureNeedsOnlyMicrophoneNotInputMonitoring() async {
        let keys = FakeKeys(); let audio = FakeAudio(); let clock = FakeClock()
        let ptt = PushToTalk(keys: keys, audio: audio, now: { clock.time })
        ptt.permissions = .init(microphone: .granted, inputMonitoring: .denied)
        ptt.toggleUICapture()
        XCTAssertEqual(ptt.state, .listening)
        XCTAssertEqual(audio.starts, 1)
        ptt.permissions = .init(microphone: .granted, inputMonitoring: .denied)
        XCTAssertEqual(ptt.state, .listening, "UI capture survives missing Input Monitoring")
        ptt.cancel()
        ptt.permissions = .init(microphone: .denied, inputMonitoring: .granted)
        ptt.toggleUICapture()
        XCTAssertNotEqual(ptt.state, .listening)
    }
    func testUICaptureMicrophoneRevocationCancelsAndDiscards() async {
        let (ptt, _, audio, _) = fixture()
        defer { ptt.shutdown() }
        ptt.toggleUICapture()
        let operation = ptt.operationID
        ptt.permissions = .init(microphone: .granted, inputMonitoring: .denied)
        XCTAssertEqual(ptt.state, .listening)
        XCTAssertEqual(audio.stops, 0)
        ptt.permissionProvider = { .init(microphone: .denied, inputMonitoring: .denied) }
        ptt.tick()
        XCTAssertEqual(ptt.state, .idle)
        XCTAssertEqual(audio.stops, 1)
        XCTAssertGreaterThan(ptt.operationID, operation)
        ptt.toggleUICapture()
        XCTAssertEqual(audio.starts, 1, "revoked UI capture cannot restart")
    }
    func testOnCancelFiresForUserCancelNotStateTransitions() async {
        let (ptt, keys, _, _) = fixture()
        defer { ptt.shutdown() }
        var cancels = 0
        ptt.onCancel = { cancels += 1 }
        ptt.cancel()
        XCTAssertEqual(cancels, 0, "idle cancel is not a user cancellation")
        keys.send(.press)
        XCTAssertEqual(ptt.state, .listening)
        ptt.cancel()
        XCTAssertEqual(ptt.state, .idle)
        XCTAssertEqual(cancels, 1)
        ptt.setState(.speaking)
        ptt.setState(.idle)
        XCTAssertEqual(cancels, 1, "internal state transitions never fire onCancel")
        ptt.setState(.speaking)
        ptt.cancel()
        XCTAssertEqual(cancels, 2)
    }
    private func fixture() -> (PushToTalk, FakeKeys, FakeAudio, FakeClock) {
        let keys = FakeKeys(); let audio = FakeAudio(); let clock = FakeClock()
        let ptt = PushToTalk(keys: keys, audio: audio, now: { clock.time })
        ptt.permissions = .init(microphone: .granted, inputMonitoring: .granted)
        ptt.start()
        return (ptt, keys, audio, clock)
    }
    func testLivePermissionProviderPreventsStaleGrantCapture() async {
        let (ptt, keys, audio, _) = fixture()
        ptt.permissionProvider = { .init(microphone: .denied, inputMonitoring: .granted) }
        keys.send(.press)
        XCTAssertEqual(audio.starts, 0)
        XCTAssertEqual(ptt.state, .idle)
    }
    func testHardwareTimestampsDiscardTapDespiteSlowDelivery() async {
        let (ptt, keys, audio, clock) = fixture()
        keys.eventTimestamp = 10; keys.send(.press)
        clock.time = 12; keys.eventTimestamp = 10.1; keys.send(.release)
        XCTAssertEqual(ptt.state, .idle)
        XCTAssertEqual(audio.stops, 1)
    }
    func testAudioFailureDuringCaptureCancelsRatherThanEmitting() async {
        let (ptt, keys, audio, _) = fixture()
        keys.send(.press); audio.captureFailed = true; ptt.tick()
        XCTAssertEqual(ptt.state, .error)
        XCTAssertEqual(audio.stops, 1)
        keys.send(.release)
        XCTAssertEqual(audio.stops, 1)
    }
    func testOldPlaybackCompletionCannotCancelBargeInCapture() async {
        let (ptt, keys, audio, _) = fixture()
        ptt.setState(.speaking)
        let playbackID = ptt.operationID
        keys.send(.press)
        XCTAssertFalse(ptt.complete(operation: playbackID, state: .speaking))
        XCTAssertEqual(ptt.state, .listening)
        XCTAssertEqual(audio.stops, 0)
        ptt.shutdown()
    }
    func testOldSpeechCompletionCannotCancelNewCapture() async {
        let (ptt, keys, audio, clock) = fixture()
        keys.send(.press); clock.time = 11; keys.send(.release)
        let firstID = ptt.operationID
        keys.send(.press)
        XCTAssertFalse(ptt.complete(operation: firstID, state: .thinking))
        XCTAssertEqual(ptt.state, .listening)
        XCTAssertEqual(audio.stops, 1)
        ptt.shutdown()
    }
    func testCurrentOperationCompletionReturnsToIdle() async {
        let (ptt, keys, _, clock) = fixture()
        keys.send(.press); clock.time = 11; keys.send(.release)
        XCTAssertTrue(ptt.complete(operation: ptt.operationID, state: .thinking))
        XCTAssertEqual(ptt.state, .idle)
    }
    /// RC7 regression: with the router offline, a failed turn (no speech
    /// recognized) used to leave a sticky shell error, so every later
    /// successful reply ended in "Needs attention" with the Face Idle.
    func testReplyCompleteWithHubOfflineLeavesNoAttention() async {
        let (ptt, keys, _, clock) = fixture()
        let machine = AppStateMachine(onboardingComplete: true) // hub never connects
        var attention = VoiceTurnAttention()
        var previous = ptt.state
        // Same wiring as ShellModel.configureTalk's onChange.
        ptt.onChange = {
            if ptt.state == .listening && previous != .listening { attention.turnStarted() }
            previous = ptt.state
        }
        attention.turnFailed("No speech detected") // earlier failed turn
        keys.send(.press)
        XCTAssertNil(attention.failure, "a new turn clears the previous turn's failure")
        clock.time = 11; keys.send(.release)
        XCTAssertEqual(ptt.state, .thinking)
        attention.turnDelivered()                   // transcript reached the runtime
        ptt.setState(.speaking)                     // Face begins the reply
        let playback = ptt.operationID
        XCTAssertTrue(ptt.complete(operation: playback, state: .speaking))
        XCTAssertEqual(ptt.state, .idle)
        XCTAssertEqual(machine.state, .offline)
        XCTAssertNil(attention.failure)
        ptt.shutdown()
    }
    func testFailedTurnAttentionIsClearedByNextTurnOnly() {
        var attention = VoiceTurnAttention()
        XCTAssertNil(attention.failure)
        attention.turnFailed("No speech detected")
        XCTAssertEqual(attention.failure, "No speech detected")
        attention.turnStarted()
        XCTAssertNil(attention.failure)
        attention.turnFailed("Local runtime error")
        attention.turnDelivered()
        XCTAssertNil(attention.failure)
    }
    func testCancelDuringPlaybackStopsAndDoesNotLeaveSpeaking() async {
        let (ptt, _, _, _) = fixture()
        var stops = 0
        ptt.setState(.speaking); let id = ptt.operationID
        ptt.stopPlayback = { stops += 1 }
        ptt.cancel()
        XCTAssertEqual(ptt.state, .idle)
        XCTAssertEqual(stops, 1)
        XCTAssertFalse(ptt.complete(operation: id, state: .speaking))
    }
    func testHoldReleaseEmitsTimestampedPCM() async {
        let keys = FakeKeys()
        let audio = FakeAudio()
        var time = 10.0
        let ptt = PushToTalk(keys: keys, audio: audio, now: { time })
        ptt.permissions = .init(microphone: .granted, inputMonitoring: .granted)
        ptt.start()
        var events = ptt.speechInput.makeAsyncIterator()
        keys.send(.press)
        XCTAssertEqual(ptt.state, .listening)
        time = 11
        keys.send(.release)
        XCTAssertEqual(ptt.state, .thinking)
        guard case .utterance(let utterance) = await events.next() else { return XCTFail("No utterance") }
        XCTAssertEqual(utterance.startedAt, 10)
        XCTAssertEqual(utterance.endedAt, 11)
        XCTAssertEqual(utterance.frames.first?.samples, [0.5, -0.5])
        XCTAssertEqual(audio.stops, 1)
    }
}

@MainActor private final class FakeClock { var time = 10.0 }

@MainActor
private final class FakeKeys: PushToTalkKeySource {
    var onEvent: ((PushToTalkKeyEvent) -> Void)?
    var allowed = true
    var allowsLiveFrames = true
    var eventTimestamp: TimeInterval?
    func start() -> Bool { allowed }
    func stop() {}
    func send(_ event: PushToTalkKeyEvent) { onEvent?(event) }
}

@MainActor
private final class FakeAudio: AudioCapture {
    let frames: AsyncStream<PCMFrame>
    let live: AsyncStream<PCMFrame>.Continuation
    init() { (frames, live) = AsyncStream.makeStream(bufferingPolicy: .bufferingNewest(8)) }
    var inputLevel: Float { 0.5 }
    var stops = 0
    var starts = 0
    var discards = 0
    func discardParkedGraph() { discards += 1 }
    var fail = false
    var captureFailed = false
    var result = [PCMFrame(samples: [0.5, -0.5], sampleRate: 16000, timestamp: 10)]
    func start() throws { starts += 1; if fail { throw CocoaError(.fileReadUnknown) } }
    func stop() -> [PCMFrame] {
        stops += 1
        return result
    }
}
