import AppKit
import FaceMac
import SoftmaxCore
import XCTest
@testable import Softmax

/// Events are made here and handed to the key source, so no event tap is started.
@MainActor
final class TalkKeyTypingTests: XCTestCase, @unchecked Sendable {
    /// The real key source, without the tap and the Input Monitoring grant that `start` needs.
    @MainActor private final class Keys: PushToTalkKeySource {
        let key = GlobalTalkKey()
        var onEvent: ((PushToTalkKeyEvent) -> Void)? {
            get { key.onEvent }
            set { key.onEvent = newValue }
        }
        var eventTimestamp: TimeInterval? { key.eventTimestamp }
        var allowsLiveFrames: Bool { key.allowsLiveFrames }
        var time = 10.0
        init() { key.now = { [unowned self] in time } }
        func start() -> Bool { true }
        func stop() {}
    }

    @MainActor private final class Audio: AudioCapture {
        let frames = AsyncStream<PCMFrame> { $0.finish() }
        var inputLevel: Float { 0 }
        var stops = 0
        func start() throws {}
        func stop() -> [PCMFrame] {
            stops += 1
            return [PCMFrame(samples: [0.5, -0.5], sampleRate: 16000, timestamp: 0)]
        }
    }

    @MainActor private final class Talk {
        let keys = Keys()
        let audio = Audio()
        let ptt: PushToTalk

        init(_ mode: TalkMode = .hold) {
            ptt = PushToTalk(keys: keys, audio: audio, now: { 10 })
            ptt.mode = mode
            ptt.permissions = .init(microphone: .granted, inputMonitoring: .granted)
            ptt.start()
        }

        func send(_ code: CGKeyCode, _ type: CGEventType, at time: Double, flags: UInt64 = 0,
                  repeated: Bool = false) throws {
            let event = try XCTUnwrap(CGEvent(keyboardEventSource: nil, virtualKey: code, keyDown: type != .keyUp))
            event.type = type
            event.flags = CGEventFlags(rawValue: flags)
            event.timestamp = UInt64(time * 1_000_000_000)
            event.setIntegerValueField(.keyboardEventAutorepeat, value: repeated ? 1 : 0)
            keys.time = time
            keys.key.receive(type, event)
        }

        func option(down: Bool, at time: Double) throws {
            try send(61, .flagsChanged, at: time, flags: down ? TalkKeyTypingTests.rightOption : 0)
        }

        func type(at time: Double, flags: UInt64 = 0) throws {
            try send(0, .keyDown, at: time, flags: flags)
            try send(0, .keyUp, at: time, flags: flags)
        }
    }

    private static let rightOption = CGEventFlags.maskAlternate.rawValue | 0x40

    /// The stream is ordered, so the first value proves that nothing was sent before it.
    private func assertFirstUtterance(_ talk: Talk, from start: Double, to end: Double,
                                      line: UInt = #line) async {
        var inputs = talk.ptt.speechInput.makeAsyncIterator()
        guard case .utterance(let utterance) = await inputs.next() else {
            return XCTFail("No utterance", line: line)
        }
        XCTAssertEqual(utterance.startedAt, start, line: line)
        XCTAssertEqual(utterance.endedAt, end, line: line)
    }

    func testCommandOptionTypesWithoutPressOrHideWhenCommandIsFirst() throws {
        for cmd in [54, 55] {
            for opt in [58, 61] {
                let talk = Talk()
                talk.keys.key.keyCode = opt
                var types = 0, hides = 0, presses = 0
                talk.keys.key.onType = { types += 1 }
                talk.keys.key.onHide = { hides += 1 }
                talk.keys.key.onEvent = { if case .press = $0 { presses += 1 } }
                let command = CGEventFlags.maskCommand.rawValue | (cmd == 54 ? 0x10 : 0x8)
                let option = CGEventFlags.maskAlternate.rawValue | (opt == 58 ? 0x20 : 0x40)
                try talk.send(CGKeyCode(cmd), .flagsChanged, at: 10, flags: command)
                try talk.send(CGKeyCode(opt), .flagsChanged, at: 10.1, flags: command | option)
                XCTAssertEqual(types, 0)
                try talk.send(CGKeyCode(cmd), .flagsChanged, at: 10.2, flags: option)
                try talk.send(CGKeyCode(opt), .flagsChanged, at: 10.3)
                XCTAssertEqual(types, 1)
                XCTAssertEqual(presses, 0)
                XCTAssertEqual(hides, 0)
                talk.ptt.shutdown()
            }
        }
    }

    func testOptionFirstCancelsProvisionalCaptureAndDoubleTap() throws {
        for mode in [TalkMode.hold, .toggle] {
            for secondTap in [false, true] {
                let talk = Talk(mode)
                var types = 0, hides = 0, starts = 0
                talk.ptt.willStartCapture = { starts += 1 }
                talk.keys.key.onType = { types += 1 }
                talk.keys.key.onHide = { hides += 1 }
                if secondTap {
                    try talk.option(down: true, at: 9.8)
                    try talk.option(down: false, at: 9.9)
                }
                try talk.option(down: true, at: 10)
                let command = CGEventFlags.maskCommand.rawValue | 0x8
                try talk.send(55, .flagsChanged, at: 10.1, flags: Self.rightOption | command)
                XCTAssertEqual(talk.ptt.state, .idle)
                try talk.send(55, .flagsChanged, at: 10.2, flags: Self.rightOption)
                try talk.option(down: false, at: 10.3)
                talk.keys.time = 11; talk.ptt.tick()
                XCTAssertEqual(types, 1)
                XCTAssertEqual(hides, 0)
                XCTAssertEqual(starts, 1, "only the provisional Option press can start capture")
                XCTAssertEqual(talk.ptt.state, .idle, "cancelled speech must not be sent")
                talk.ptt.shutdown()
            }
        }
    }

    func testTypingChordRejectsKeysClicksAndExtraModifiers() throws {
        for interruption in [CGEventType.keyDown, .leftMouseDown, .rightMouseDown, .otherMouseDown, .flagsChanged] {
            let talk = Talk()
            var types = 0, hides = 0, presses = 0
            talk.keys.key.onType = { types += 1 }
            talk.keys.key.onHide = { hides += 1 }
            talk.keys.key.onEvent = { if case .press = $0 { presses += 1 } }
            let command = CGEventFlags.maskCommand.rawValue | 0x8
            let pair = command | Self.rightOption
            try talk.send(55, .flagsChanged, at: 10, flags: command)
            try talk.send(61, .flagsChanged, at: 10.1, flags: pair)
            try talk.send(interruption == .flagsChanged ? 56 : 34, interruption, at: 10.2,
                          flags: pair | (interruption == .flagsChanged ? CGEventFlags.maskShift.rawValue : 0))
            try talk.send(55, .flagsChanged, at: 10.3, flags: Self.rightOption)
            try talk.option(down: false, at: 10.4)
            XCTAssertEqual(types, 0)
            XCTAssertEqual(hides, 0)
            XCTAssertEqual(presses, 0)
            talk.ptt.shutdown()
        }
    }

    func testTypingChordIgnoredDuringShortcutRecordingAndAfterTapReset() throws {
        let talk = Talk()
        var types = 0
        talk.keys.key.onType = { types += 1 }
        talk.keys.key.recording = true
        talk.keys.key.mayRecord = { true }
        let command = CGEventFlags.maskCommand.rawValue | 0x8
        try talk.send(55, .flagsChanged, at: 10, flags: command)
        try talk.send(61, .flagsChanged, at: 10.1, flags: command | Self.rightOption)
        try talk.send(55, .flagsChanged, at: 10.2, flags: Self.rightOption)
        try talk.option(down: false, at: 10.3)
        XCTAssertEqual(types, 0)
        try talk.send(55, .flagsChanged, at: 11, flags: command)
        try talk.send(61, .flagsChanged, at: 11.1, flags: command | Self.rightOption)
        try talk.send(0, .tapDisabledByTimeout, at: 11.2)
        try talk.send(55, .flagsChanged, at: 11.3, flags: Self.rightOption)
        try talk.option(down: false, at: 11.4)
        XCTAssertEqual(types, 0)
        talk.ptt.shutdown()
    }

    func testDoubleTapHidesWithoutSpeechOrSecondStartInEitherMode() async throws {
        for mode in [TalkMode.hold, .toggle] {
            for code in [CGKeyCode(58), CGKeyCode(61)] {
                let talk = Talk(mode)
                talk.keys.key.keyCode = Int(code)
                let model = ShellModel(testing: true)
                let face = FacePanelController(shell: model)
                face.show()
                var starts = 0
                talk.ptt.willStartCapture = { starts += 1; face.show() }
                talk.keys.key.onHide = { face.hide() }
                let flags = CGEventFlags.maskAlternate.rawValue | (code == 58 ? 0x20 : 0x40)
                try talk.send(code, .flagsChanged, at: 10, flags: flags)
                try talk.send(code, .flagsChanged, at: 10.1)
                // Over 250 ms since first press: toggle must not finish/send here.
                try talk.send(code, .flagsChanged, at: 10.4, flags: flags)
                try talk.send(code, .flagsChanged, at: 10.5)
                XCTAssertFalse(model.faceHost.visible)
                XCTAssertEqual(starts, 1)
                XCTAssertEqual(talk.ptt.state, .idle)
                await Task.yield()
                XCTAssertFalse(model.faceHost.visible, "no queued talk-key re-show")
                try talk.send(code, .flagsChanged, at: 20, flags: flags)
                if mode == .hold {
                    try talk.send(code, .flagsChanged, at: 21)
                } else {
                    try talk.send(code, .flagsChanged, at: 21)
                    try talk.send(code, .flagsChanged, at: 22, flags: flags)
                    talk.keys.time = 22.25; talk.ptt.tick()
                }
                await assertFirstUtterance(talk, from: 20, to: mode == .hold ? 21 : 22)
                talk.ptt.shutdown(); face.hide()
            }
        }
    }

    func testDoubleTapDiscardsAlreadyListeningToggleCapture() async throws {
        for code in [CGKeyCode(58), CGKeyCode(61)] {
            let talk = Talk(.toggle)
            talk.keys.key.keyCode = Int(code)
            let flags = CGEventFlags.maskAlternate.rawValue | (code == 58 ? 0x20 : 0x40)
            var hides = 0
            talk.keys.key.onHide = { hides += 1 }
            try talk.send(code, .flagsChanged, at: 10, flags: flags)
            try talk.send(code, .flagsChanged, at: 10.2)
            talk.keys.time = 11; talk.ptt.tick()
            try talk.send(code, .flagsChanged, at: 12, flags: flags)
            XCTAssertEqual(talk.ptt.state, .listening)
            XCTAssertEqual(talk.audio.stops, 0)
            try talk.send(code, .flagsChanged, at: 12.2)
            try talk.send(code, .flagsChanged, at: 12.5, flags: flags)
            try talk.send(code, .flagsChanged, at: 12.6)
            XCTAssertEqual(hides, 1)
            XCTAssertEqual(talk.ptt.state, .idle)
            talk.keys.time = 13; talk.ptt.tick()
            try talk.send(code, .flagsChanged, at: 20, flags: flags)
            try talk.send(code, .flagsChanged, at: 20.2)
            try talk.send(code, .flagsChanged, at: 22, flags: flags)
            talk.keys.time = 22.25; talk.ptt.tick()
            await assertFirstUtterance(talk, from: 20, to: 22)
            talk.ptt.shutdown()
        }
    }

    func testInterruptedGesturesNeverHide() throws {
        for interruption in [CGEventType.keyDown, .leftMouseDown, .rightMouseDown, .otherMouseDown, .flagsChanged] {
            let talk = Talk()
            var hides = 0
            talk.keys.key.onHide = { hides += 1 }
            try talk.option(down: true, at: 10)
            try talk.option(down: false, at: 10.1)
            try talk.send(55, interruption, at: 10.15, flags: CGEventFlags.maskCommand.rawValue | 0x8)
            try talk.option(down: true, at: 10.2)
            try talk.option(down: false, at: 10.3)
            XCTAssertEqual(hides, 0)
            talk.ptt.shutdown()
        }
    }

    func testGestureWithNonOptionTalkKeyAndRecordingSuppression() throws {
        let talk = Talk()
        talk.keys.key.keyCode = 96
        var hides = 0
        talk.keys.key.onHide = { hides += 1 }
        for recording in [true, false] {
            talk.keys.key.recording = recording
            talk.keys.key.mayRecord = { true }
            try talk.option(down: true, at: 10)
            try talk.option(down: false, at: 10.1)
            try talk.option(down: true, at: 10.2)
            try talk.option(down: false, at: 10.3)
            XCTAssertEqual(hides, recording ? 0 : 1)
        }
        talk.ptt.shutdown()
    }

    func testTypingWithTheTalkKeySendsNothingInHoldMode() async throws {
        let talk = Talk()
        try talk.option(down: true, at: 10)
        XCTAssertEqual(talk.ptt.state, .listening)
        try talk.type(at: 10.5, flags: Self.rightOption)
        XCTAssertEqual(talk.ptt.state, .idle)
        XCTAssertEqual(talk.audio.stops, 1)
        try talk.type(at: 10.6, flags: Self.rightOption)
        try talk.option(down: false, at: 11)
        XCTAssertEqual(talk.ptt.state, .idle)

        // Right Option alone still talks.
        try talk.option(down: true, at: 20)
        try talk.option(down: false, at: 21)
        XCTAssertEqual(talk.ptt.state, .thinking)
        await assertFirstUtterance(talk, from: 20, to: 21)
        talk.ptt.shutdown()
    }

    func testTypingWithTheTalkKeySendsNothingInToggleMode() async throws {
        let talk = Talk(.toggle)
        try talk.option(down: true, at: 10)
        try talk.type(at: 10.5, flags: Self.rightOption)
        try talk.option(down: false, at: 11)
        XCTAssertEqual(talk.ptt.state, .idle)

        try talk.option(down: true, at: 20)
        try talk.option(down: false, at: 20.1)
        XCTAssertEqual(talk.ptt.state, .listening)
        try talk.option(down: true, at: 30)
        try talk.option(down: false, at: 30.1)
        XCTAssertEqual(talk.ptt.state, .listening, "stop tap is provisional")
        talk.keys.time = 30.451; talk.ptt.tick()
        XCTAssertEqual(talk.ptt.state, .thinking)
        await assertFirstUtterance(talk, from: 20, to: 30)
        talk.ptt.shutdown()
    }

    func testTypingDoesNotDiscardAToggleRecording() async throws {
        let talk = Talk(.toggle)
        try talk.option(down: true, at: 10)
        try talk.option(down: false, at: 11)
        try talk.type(at: 12)
        XCTAssertEqual(talk.ptt.state, .listening, "typed after the key was released")
        try talk.option(down: true, at: 30)
        XCTAssertEqual(talk.ptt.state, .listening)
        talk.keys.time = 30.25; talk.ptt.tick()
        XCTAssertEqual(talk.ptt.state, .thinking, "long stop press can no longer hide")
        try talk.type(at: 30.3, flags: Self.rightOption)
        XCTAssertEqual(talk.ptt.state, .thinking, "the press that stops has sent the request")
        try talk.option(down: false, at: 30.4)
        await assertFirstUtterance(talk, from: 10, to: 30)
        talk.ptt.shutdown()
    }

    func testRecordingFromTheTalkButtonSurvivesTyping() throws {
        let talk = Talk(.toggle)
        talk.ptt.toggleUICapture(at: 10)
        try talk.type(at: 11)
        XCTAssertEqual(talk.ptt.state, .listening)
        XCTAssertEqual(talk.audio.stops, 0)
        talk.ptt.shutdown()
    }

    func testRepeatOfAKeyHeldBeforeTalkingDoesNotCancel() throws {
        let talk = Talk()
        try talk.option(down: true, at: 10)
        try talk.send(0, .keyDown, at: 10.5, flags: Self.rightOption, repeated: true)
        XCTAssertEqual(talk.ptt.state, .listening)
        talk.ptt.shutdown()
    }

    func testOrdinaryTalkKeyIgnoresOtherKeys() async throws {
        let talk = Talk()
        talk.keys.key.keyCode = 96 // F5
        try talk.send(96, .keyDown, at: 10)
        try talk.type(at: 10.5)
        XCTAssertEqual(talk.ptt.state, .listening)
        try talk.send(96, .keyUp, at: 11)
        await assertFirstUtterance(talk, from: 10, to: 11)
        talk.ptt.shutdown()
    }
}
