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

    @MainActor func testAReminderWaitsForAReplyOnScreenAndStaysUntilItIsClosed() {
        var time = 0.0, closed: [Int] = []
        let presenter = ReplyPresenter(now: { time })
        presenter.modes = .init(voice: false, text: false)
        presenter.onRemindersDismissed = { closed += $0 }
        presenter.modes.text = true
        presenter.set("Reply.", chunk: 0, turn: "a")
        XCTAssertFalse(presenter.remind("Tea", ids: [1]))
        presenter.dismiss(); presenter.modes.text = false
        XCTAssertTrue(presenter.remind("Tea", ids: [1]))
        XCTAssertEqual(presenter.visibleText, "Tea", "shown whatever the reply choices are")
        presenter.finish(); time = 9_999; presenter.tick()
        XCTAssertEqual(presenter.visibleText, "Tea"); XCTAssertTrue(presenter.isShowingReminder)
        presenter.notice("Not sent.")
        XCTAssertEqual(presenter.visibleText, "Not sent.", "a failure is never hidden by a reminder")
        XCTAssertFalse(presenter.isShowingReminder); XCTAssertFalse(presenter.remind("Tea", ids: [1]))
        presenter.set("Reply.", chunk: 0, turn: "b"); presenter.finish("b")
        XCTAssertNil(presenter.visibleText)
        XCTAssertEqual(closed, [], "a new turn does not close it")
        XCTAssertTrue(presenter.remind("Tea", ids: [1]))
        presenter.withdrawReminder(2); XCTAssertEqual(presenter.visibleText, "Tea")
        presenter.dismiss()
        XCTAssertNil(presenter.visibleText); XCTAssertEqual(closed, [1])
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

    @MainActor func testLastReplyComesBackAfterExpiryDismissAndClearWithTheNormalExpiry() {
        var time = 0.0
        let presenter = ReplyPresenter(now: { time })
        XCTAssertFalse(presenter.canShowLast)
        presenter.showLast(); XCTAssertNil(presenter.visibleText)
        presenter.set("One.", chunk: 0, turn: "a"); presenter.set("Two.", chunk: 1, turn: "a"); presenter.finish("a")
        time = 7; presenter.tick(); XCTAssertNil(presenter.visibleText)
        XCTAssertTrue(presenter.canShowLast)
        presenter.showLast(); XCTAssertEqual(presenter.visibleText, "One. Two.")
        time = 12; presenter.tick(); XCTAssertNotNil(presenter.visibleText)
        time = 13; presenter.tick(); XCTAssertNil(presenter.visibleText, "it expires again")
        presenter.showLast(); presenter.dismiss(); XCTAssertNil(presenter.visibleText, "close works")
        presenter.showLast(); XCTAssertEqual(presenter.visibleText, "One. Two.")
        presenter.clear(); XCTAssertNil(presenter.visibleText)
        presenter.showLast(); XCTAssertEqual(presenter.visibleText, "One. Two.")
    }

    @MainActor func testLastReplyShowsWithTextRepliesOffAndIsNeverANoticeOrReminder() {
        var time = 0.0
        let presenter = ReplyPresenter(now: { time })
        presenter.modes = .init(voice: true, text: false)
        presenter.notice("Not sent."); XCTAssertFalse(presenter.canShowLast)
        presenter.clear()
        XCTAssertTrue(presenter.remind("Tea", ids: [1])); XCTAssertFalse(presenter.canShowLast)
        presenter.dismiss()
        presenter.set(ReplyPresenter.audioOnlyNotice, chunk: .max, turn: "audio"); presenter.finish()
        XCTAssertFalse(presenter.canShowLast)
        presenter.set("Spoken.", chunk: 0, turn: "a"); presenter.finish()
        XCTAssertNil(presenter.visibleText)
        presenter.showLast(); XCTAssertEqual(presenter.visibleText, "Spoken.", "the person asked")
        time = 7; presenter.tick(); XCTAssertNil(presenter.visibleText)
        presenter.notice("Not heard.")
        presenter.showLast(); XCTAssertEqual(presenter.visibleText, "Spoken.", "a notice gives way")
        presenter.clear()
        XCTAssertTrue(presenter.remind("Tea", ids: [2]))
        XCTAssertFalse(presenter.canShowLast)
        presenter.showLast(); XCTAssertEqual(presenter.visibleText, "Tea", "a reminder stays")
        presenter.dismiss()
        presenter.showLast(); XCTAssertEqual(presenter.visibleText, "Spoken.")
        XCTAssertFalse(presenter.remind("Tea", ids: [3]), "a reminder waits for it, as for any reply")
    }

    @MainActor func testLastReplyNeverReplacesAReplyThatIsComingIn() {
        var time = 0.0
        let presenter = ReplyPresenter(now: { time })
        presenter.set("Old.", chunk: 0, turn: "a"); presenter.finish()
        presenter.begin("b")
        XCTAssertFalse(presenter.canShowLast, "a new turn without words yet")
        presenter.showLast(); XCTAssertNil(presenter.visibleText); XCTAssertEqual(presenter.turn, "b")
        presenter.set("New", chunk: 0, turn: "b"); presenter.dismiss()
        presenter.showLast(); XCTAssertEqual(presenter.visibleText, "New")
        time = 500; presenter.tick(); XCTAssertEqual(presenter.visibleText, "New", "still coming in")
        presenter.set("words.", chunk: 1, turn: "b"); XCTAssertEqual(presenter.visibleText, "New words.")
        presenter.clear(); presenter.showLast()
        presenter.set("More.", chunk: 2, turn: "b")
        XCTAssertEqual(presenter.visibleText, "New words. More.", "a late part joins the reply shown again")
        presenter.set("Next.", chunk: 0, turn: "c"); XCTAssertEqual(presenter.visibleText, "Next.")
        presenter.finish(); presenter.clear(); presenter.showLast()
        XCTAssertEqual(presenter.visibleText, "Next.", "the newest reply is kept")
        presenter.modes.text = false
        XCTAssertEqual(presenter.visibleText, "Next.")
        presenter.set("Hidden.", chunk: 0, turn: "d")
        XCTAssertNil(presenter.visibleText, "asking covers only the reply asked for")
    }
}
