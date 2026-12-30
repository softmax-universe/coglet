import AppKit
import XCTest
@testable import SoftmaxCore
@testable import Softmax

final class EscapeDismissalTests: XCTestCase {
    @MainActor
    func testRealBubbleClosesBeforeTurnStopsAndEscapeNeverHides() {
        let model = ShellModel(testing: true)
        let face = FacePanelController(shell: model)
        let overlay = OrbOverlay(model: model)
        face.onEscape = { overlay.dismissVisibleBubble() }
        face.onHide = { overlay.hideChat() }
        face.show()
        defer { face.hide() }
        // Exercise both presentations: closing a composer previously cancelled its turn.
        for typing in [false, true] {
            face.show()
            overlay.showChat(voice: false, typing: typing)
            model.faceHost.hubConversation.begin("cccccccc-cccc-cccc-cccc-cccccccccccc")
            XCTAssertTrue(face.handleLocalEscape(keyWindow: nil))
            XCTAssertFalse(overlay.dismissVisibleBubble(), "the first Escape already closed the real bubble")
            XCTAssertNotNil(model.faceHost.hubConversation.turn)
            XCTAssertTrue(model.faceHost.visible)
            face.handleGlobalEscape()
            XCTAssertNil(model.faceHost.hubConversation.turn)
            XCTAssertTrue(model.faceHost.visible)
            face.handleGlobalEscape()
            XCTAssertTrue(model.faceHost.visible)
        }
    }
}
