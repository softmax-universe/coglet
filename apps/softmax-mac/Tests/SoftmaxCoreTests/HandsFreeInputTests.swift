import XCTest
import FaceMac
@testable import SoftmaxCore

final class HandsFreeInputTests: XCTestCase {
    func testExplicitModeDecouplesOpenFromPTTState() {
        XCTAssertFalse(SpeechCaptureMode.pushToTalk.isOpen(pttListening: false, handsFreeRunning: true))
        XCTAssertTrue(SpeechCaptureMode.handsFree.isOpen(pttListening: false, handsFreeRunning: true))
        XCTAssertFalse(SpeechCaptureMode.handsFree.isOpen(pttListening: true, handsFreeRunning: false))
        XCTAssertEqual(SpeechCaptureMode.pushToTalk.rawValue, "speech.push_to_talk")
    }
    func testEndpointResetFencesOldAudioAndSilenceDoesNotStart() {
        var input = HandsFreeInput()
        let silence = PCMFrame(samples: Array(repeating: 0, count: 2400), sampleRate: 24000, timestamp: 0)
        XCTAssertFalse(input.accept(silence, operation: 1).started)
        let speech = PCMFrame(samples: Array(repeating: 0.2, count: 2400), sampleRate: 24000, timestamp: 0)
        XCTAssertTrue(input.accept(speech, operation: 1).started)
        input.reset()
        XCTAssertFalse(input.speaking)
        XCTAssertNil(input.accept(silence, operation: 2).utterance)
        XCTAssertTrue(input.accept(speech, operation: 2).started)
    }
}
