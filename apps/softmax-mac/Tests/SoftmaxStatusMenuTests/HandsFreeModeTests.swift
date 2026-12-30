import AppKit
import SwiftUI
import XCTest
import FaceMac
import SoftmaxCore
@testable import Softmax

@MainActor private final class ReplyIdentityCapture: AudioCapture {
    let (frames, continuation) = AsyncStream.makeStream(of: PCMFrame.self)
    var inputLevel: Float = 0
    var captureFailed = false
    func start() throws {}
    func stop() -> [PCMFrame] { [] }
}

@MainActor final class HandsFreeModeTests: XCTestCase {
    func testDefaultAndOpenStateAreIndependentOfPTTPlayback() {
        let model = ShellModel(testing: true)
        XCTAssertFalse(model.handsFree); XCTAssertFalse(model.handsFreeLive)
        let voice = AppRealtimeVoice(shell: model)
        defer { voice.close() }
        XCTAssertFalse(voice.isOpen)
        model.ptt.setState(.listening); XCTAssertTrue(voice.isOpen)
        model.ptt.setState(.speaking); XCTAssertFalse(voice.isOpen)
    }
    func testCompletedTextReplyExpiresWhileContinuousCaptureRemainsOpen() {
        var now: TimeInterval = 0
        let presenter = ReplyPresenter(now: { now })
        let model = ShellModel(testing: true)
        model.replies = ReplyController(defaults: nil, observesOutput: false, presenter: presenter)
        let voice = AppRealtimeVoice(shell: model)
        defer { voice.close() }
        model.handsFreeLive = true
        model.ptt.setState(.speaking)
        let operation = model.ptt.operationID
        voice.session.onReplyText?("A text-only reply.", 7)
        voice.finishProviderTurn(continuousCaptureOpen: true)
        XCTAssertEqual(presenter.visibleText, "A text-only reply.")
        now = ReplyPresenter.readingTime("A text-only reply.") + 1
        presenter.tick()
        XCTAssertNil(presenter.visibleText)
        XCTAssertTrue(model.handsFreeLive)
        XCTAssertEqual(model.ptt.operationID, operation, "reply completion must not end continuous input")
    }
    func testReplyIdentitySurvivesCaptureReenableAndSwitchToPTT() async throws {
        let presenter = ReplyPresenter(now: { 0 }) // predecessor never expires during this test
        let model = ShellModel(testing: true)
        model.replies = ReplyController(defaults: nil, observesOutput: false, presenter: presenter)
        let voice = AppRealtimeVoice(shell: model)
        defer { voice.close() }
        for lifetime in 1...2 {
            // The real mode transition fences the session even though testing
            // deliberately refuses to open physical microphone hardware.
            voice.captureModeChanged()
            let audio = ReplyIdentityCapture()
            let capture = HandsFreeCapture { audio }
            var operation: UInt64?
            capture.onBegin = { operation = $0 }
            try capture.start()
            audio.continuation.yield(PCMFrame(samples: Array(repeating: 0.2, count: 2400),
                sampleRate: 24000, timestamp: ProcessInfo.processInfo.systemUptime))
            for _ in 0..<200 where operation == nil { try await Task.sleep(for: .milliseconds(5)) }
            XCTAssertEqual(operation, 1, "each new capture restarts its local operation counter")
            voice.session.onReplyText?("Reply \(lifetime)", operation ?? 1)
            voice.session.onReplyText?(" complete.", operation ?? 1)
            voice.finishProviderTurn(continuousCaptureOpen: true)
            XCTAssertEqual(presenter.visibleText, "Reply \(lifetime) complete.")
            capture.stop()
            XCTAssertEqual(presenter.visibleText, "Reply \(lifetime) complete.", "stop must not hide the regression")
        }
        voice.captureModeChanged()
        voice.session.onReplyText?("PTT reply.", 1)
        XCTAssertEqual(presenter.visibleText, "PTT reply.", "PTT and Hands-Free counters may overlap")
    }
    func testStopIsSynchronousAndNativeToggleDoesNotPersistConsent() {
        let model = ShellModel(testing: true)
        model.handsFree = true
        model.stopHandsFree()
        XCTAssertFalse(model.handsFree); XCTAssertFalse(model.handsFreeLive)
        XCTAssertFalse(ShellModel(testing: true).handsFree)
    }
    func testLiveMicBadgeFitsOrbAtEveryTextSizeAndAppearance() {
        _ = NSApplication.shared
        let model = ShellModel(testing: true)
        let voice = AppRealtimeVoice(shell: model)
        defer { voice.close() }
        voice.showHandsFreeLive(true)
        for scale in [1.0, 1.3, 1.6] {
            for scheme in [ColorScheme.light, .dark] {
                let view = NSHostingView(rootView: BabybearPresence(host: model.faceHost, visible: true)
                    .environment(\.softmaxTextScale, scale).environment(\.colorScheme, scheme)
                    .frame(width: 68, height: 68))
                view.frame = NSRect(x: 0, y: 0, width: 68, height: 68)
                view.layoutSubtreeIfNeeded()
                XCTAssertEqual(view.fittingSize.width, 68, accuracy: 1)
                XCTAssertEqual(view.fittingSize.height, 68, accuracy: 1)
                XCTAssertTrue(model.faceHost.liveMicrophone)
            }
        }
    }
}
