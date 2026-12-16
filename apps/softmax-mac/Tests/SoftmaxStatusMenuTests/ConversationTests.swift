import AppKit
import SwiftUI
import XCTest
@testable import Softmax

final class ConversationTests: XCTestCase {
    @MainActor
    func testDraftReturnUsesNativeCommandAndUpdatesBinding() {
        var text = "Hello Cogent"
        var focused = false
        var sends = 0
        let view = ConversationDraftEditor(text: Binding(get: { text }, set: { text = $0 }),
            focused: Binding(get: { focused }, set: { focused = $0 }), submit: { sends += 1 })
        let coordinator = view.makeCoordinator()
        let editor = NSTextView()
        XCTAssertTrue(coordinator.textView(editor, doCommandBy: #selector(NSResponder.insertNewline(_:))))
        XCTAssertEqual(sends, 1)
        XCTAssertFalse(coordinator.textView(editor, doCommandBy: #selector(NSResponder.insertLineBreak(_:))))
        editor.string = "Changed"
        coordinator.textDidChange(Notification(name: NSText.didChangeNotification, object: editor))
        XCTAssertEqual(text, "Changed")
    }

    @MainActor
    func testOfflineTextRefusesWithoutShowingTurn() async {
        let model = ShellModel(testing: true)
        XCTAssertFalse(model.routerConnected)
        XCTAssertFalse(model.canSendText)
        let blank = await model.submitText(" \n ")
        let offline = await model.submitText("Keep my draft")
        XCTAssertFalse(blank)
        XCTAssertFalse(offline)
        XCTAssertTrue(model.conversationTurns.isEmpty)
        XCTAssertFalse(model.sendingText)
    }
}
