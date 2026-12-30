import XCTest
import FaceMac
@testable import SoftmaxCore

final class PushToTalkSuppressionTests: XCTestCase {
    @MainActor
    func testAnotherFaceStopsListeningAndTakesTheTalkKeyAndButtonAway() {
        let ptt = PushToTalk(keys: FaceTestKeys(), audio: FaceTestAudio())
        ptt.permissionProvider = { PermissionSnapshot(microphone: .granted, inputMonitoring: .granted) }
        ptt.start()
        ptt.handle(.press)
        XCTAssertEqual(ptt.state, .listening)

        ptt.suppressed = true
        XCTAssertEqual(ptt.state, .idle)
        ptt.handle(.release)
        ptt.handle(.press)
        ptt.toggleUICapture()
        XCTAssertEqual(ptt.state, .idle)

        ptt.suppressed = false
        ptt.handle(.release)
        ptt.handle(.press)
        XCTAssertEqual(ptt.state, .listening)
        ptt.shutdown()
    }
}
