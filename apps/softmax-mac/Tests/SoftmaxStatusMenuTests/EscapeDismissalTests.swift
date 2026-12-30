import AppKit
import XCTest
@testable import SoftmaxCore
@testable import Softmax

final class EscapeDismissalTests: XCTestCase {
    @MainActor
<<<<<<< b087957e415a58b68cae0e4e1fab6e519ba80133
    func testRealBubbleClosesBeforeTurnStopsAndEscapeNeverHides() {
=======
    func testEscapeMutesHandsFreeBeforeDismissingReplyLayer() {
        let model = ShellModel(testing: true)
        let face = FacePanelController(shell: model)
        face.show()
        defer { face.hide() }
        var dismissals = 0
        face.onEscape = { dismissals += 1; return true }
        for global in [false, true] {
            face.endEscapeSequence()
            dismissals = 0
            model.handsFree = true
            face.onEscape = {
                XCTAssertFalse(model.handsFree, "hardware mute must precede dismissal")
                dismissals += 1
                return true
            }
            if global { face.handleGlobalEscape() }
            else { XCTAssertTrue(face.handleLocalEscape(keyWindow: nil)) }
            XCTAssertFalse(model.handsFree, "Escape must mute even when a reply bubble is open")
            XCTAssertEqual(dismissals, 0, "the mute Escape must not dismiss the reply")
            XCTAssertTrue(model.faceHost.visible)
            face.handleGlobalEscape()
            XCTAssertEqual(dismissals, 1, "after mute, the next Escape dismisses the reply layer")
        }
    }

    @MainActor
    func testRealBubbleClosesBeforeTurnStopsAndFaceHides() {
>>>>>>> 96d26b9702534da38f0d68c91c0e2f4533d633c3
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
