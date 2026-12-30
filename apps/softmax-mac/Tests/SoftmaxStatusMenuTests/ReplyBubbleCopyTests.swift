import AppKit
import XCTest
@testable import SoftmaxCore
@testable import Softmax

@MainActor
final class ReplyBubbleCopyTests: XCTestCase {
    func testCopyTakesTheWholeReplyOnlyWhenChosenAndAnOpenMenuKeepsIt() throws {
        let pasteboard = NSPasteboard.withUniqueName()
        defer { pasteboard.releaseGlobally() }
        pasteboard.clearContents()
        XCTAssertTrue(pasteboard.setString("before", forType: .string))
        var time: TimeInterval = 0
        let presenter = ReplyPresenter(now: { time })
        let overlay = ReplyBubbleOverlay(presenter: presenter, isSpeaking: { false }, pasteboard: pasteboard)
        defer { overlay.shutdown() }
        let visible = try XCTUnwrap(NSScreen.main?.visibleFrame)
        let head = CGRect(x: visible.midX, y: visible.minY + 40, width: 120, height: 120)
        // Long enough to scroll, so that the copy is more than what fits in the bubble.
        let reply = "Run `ls -la` at 10.0.0.1:\n" + String(repeating: "then 12345 again\n", count: 80) + "done."
        presenter.set(reply, chunk: 0, turn: "a")
        presenter.finish()
        overlay.sync(anchor: head)
        let panel = try XCTUnwrap(NSApp.windows.first { $0.identifier?.rawValue == "softmax.reply_bubble" && $0.isVisible })
        XCTAssertFalse(panel.canBecomeKey)
        let content = try XCTUnwrap(panel.contentView)
        let menu = try XCTUnwrap(content.menu)
        XCTAssertEqual(menu.items.map { $0.title }, ["Copy"])

        // A right click on the bubble goes to the view that owns the menu.
        let click = try XCTUnwrap(NSEvent.mouseEvent(
            with: .rightMouseDown, location: CGPoint(x: content.frame.midX, y: content.frame.midY),
            modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: panel.windowNumber,
            context: nil, eventNumber: 0, clickCount: 1, pressure: 1))
        NSApp.postEvent(click, atStart: true)
        XCTAssertNotNil(NSApp.nextEvent(matching: .rightMouseDown, until: Date(timeIntervalSinceNow: 1),
                                        inMode: .default, dequeue: true))
        XCTAssertTrue(content.hitTest(click.locationInWindow) === content)

        let delegate = try XCTUnwrap(menu.delegate)
        delegate.menuWillOpen?(menu)
        time = 1000
        presenter.tick()
        XCTAssertEqual(presenter.visibleText, reply, "an open menu keeps the reply")
        XCTAssertEqual(pasteboard.string(forType: .string), "before", "opening the menu copies nothing")
        menu.performActionForItem(at: 0)
        XCTAssertEqual(pasteboard.string(forType: .string), reply)
        delegate.menuDidClose?(menu)
        time = 2000
        presenter.tick()
        XCTAssertNil(presenter.visibleText, "a closed menu no longer keeps the reply")

        // Nothing is on screen, so there is nothing to copy.
        overlay.sync(anchor: head)
        pasteboard.clearContents()
        menu.performActionForItem(at: 0)
        XCTAssertNil(pasteboard.string(forType: .string))
    }

    func testDismissingReplyBubbleInvokesOnDismissToStopSpeech() throws {
        let presenter = ReplyPresenter()
        var stopped = 0
        let overlay = ReplyBubbleOverlay(presenter: presenter, isSpeaking: { true }, onDismiss: { stopped += 1 })
        defer { overlay.shutdown() }
        presenter.set("Reading a long reply out loud.", chunk: 0, turn: "spoken-1")
        XCTAssertNotNil(presenter.visibleText)
        overlay.dismiss()
        XCTAssertNil(presenter.visibleText)
        XCTAssertEqual(stopped, 1)
    }
}
