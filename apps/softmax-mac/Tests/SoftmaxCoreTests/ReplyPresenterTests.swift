import XCTest
@testable import SoftmaxCore

final class ReplyPresenterTests: XCTestCase {
    func testModesAreIndependentAndMuteTurnsVoiceIntoText() {
        XCTAssertEqual(ReplyModes(), ReplyModes(voice: false, text: true, outputMuted: false))
        for (voice, text, muted, speaks, shows) in [
            (false, true, false, false, true), (true, true, false, true, true),
            (true, false, false, true, false), (false, false, false, false, false),
            (true, false, true, false, true), (true, true, true, false, true),
            (false, true, true, false, true), (false, false, true, false, false)
        ] {
            let modes = ReplyModes(voice: voice, text: text, outputMuted: muted)
            XCTAssertEqual(modes.speaks, speaks, "\(modes)")
            XCTAssertEqual(modes.showsText, shows, "\(modes)")
        }
    }

    @MainActor func testMutingMidReplyRevealsEarlierWordsAndRepeatedChunksReplace() {
        let presenter = ReplyPresenter()
        presenter.modes = .init(voice: true, text: false)
        presenter.set("One.", chunk: 0, turn: "a")
        presenter.set("Two.", chunk: 1, turn: "a")
        XCTAssertNil(presenter.visibleText)
        presenter.modes.outputMuted = true
        XCTAssertEqual(presenter.visibleText, "One. Two.")
        presenter.set("Two again.", chunk: 1, turn: "a")
        XCTAssertEqual(presenter.visibleText, "One. Two again.")
        presenter.begin("b")
        XCTAssertNil(presenter.visibleText)
        presenter.append("Hel", turn: "b"); presenter.append("lo there", turn: "b")
        XCTAssertEqual(presenter.visibleText, "Hello there")
    }

    @MainActor func testReplyStaysForReadingTimeAfterItFinishesAndIsHeldWhileInUse() {
        var time = 0.0, held = false
        let presenter = ReplyPresenter(now: { time })
        presenter.held = { held }
        presenter.set("Short reply.", chunk: 0, turn: "a")
        time = 500; presenter.tick()
        XCTAssertNotNil(presenter.visibleText, "an unfinished reply never expires")
        presenter.finish("other"); presenter.finish("a")
        time = 505; presenter.tick()
        XCTAssertNotNil(presenter.visibleText)
        held = true; time = 520; presenter.tick()
        held = false; time = 521; presenter.tick()
        XCTAssertNotNil(presenter.visibleText, "releasing the bubble leaves a moment to finish reading")
        time = 523; presenter.tick()
        XCTAssertNil(presenter.visibleText); XCTAssertNil(presenter.turn)
        XCTAssertEqual(ReplyPresenter.readingTime(String(repeating: "word ", count: 90)), 32)
        XCTAssertEqual(ReplyPresenter.readingTime(String(repeating: "word ", count: 9000)), 120)
    }

    @MainActor func testNoticeShowsWithRepliesOffButNeverReplacesAReply() {
        var time = 0.0
        let presenter = ReplyPresenter(now: { time })
        presenter.modes = .init(voice: false, text: false)
        presenter.notice("Not sent."); XCTAssertEqual(presenter.visibleText, "Not sent.")
        presenter.notice("Not heard."); XCTAssertEqual(presenter.visibleText, "Not heard.")
        time = 7; presenter.tick(); XCTAssertNil(presenter.visibleText, "a notice goes away by itself")
        presenter.notice("Not sent.")
        presenter.set("Hidden.", chunk: 0, turn: "a"); XCTAssertNil(presenter.visibleText, "a new turn ends the notice")
        presenter.modes.text = true
        XCTAssertEqual(presenter.visibleText, "Hidden.")
        presenter.notice("Stopped."); XCTAssertEqual(presenter.visibleText, "Hidden.")
    }

    @MainActor func testDismissedReplyStaysClosedUntilTheNextTurn() {
        let presenter = ReplyPresenter()
        var changes = 0; presenter.onChange = { changes += 1 }
        presenter.set("One.", chunk: 0, turn: "a"); presenter.dismiss()
        presenter.set("Two.", chunk: 1, turn: "a")
        XCTAssertNil(presenter.visibleText); XCTAssertEqual(changes, 2)
        presenter.set("Next.", chunk: 0, turn: "b")
        XCTAssertEqual(presenter.visibleText, "Next.")
    }
}
