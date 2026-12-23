import XCTest
@testable import SoftmaxCore

@MainActor final class RemindersTests: XCTestCase {
    /// 2026-12-23 10:00:00 UTC.
    private var time = Date(timeIntervalSince1970: 1_798_020_000)
    private var enabled = true
    private var shown: [String] = []
    private var chimes = 0
    private var new: [Bool] = []
    private var screenIsFree = true

    private func store() throws -> (defaults: UserDefaults, cleanup: () -> Void) {
        let suite = "reminders-\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        return (defaults, { defaults.removePersistentDomain(forName: suite) })
    }

    private func core(_ defaults: UserDefaults) -> RemindersCore {
        let core = RemindersCore(defaults: defaults, now: { self.time }, timeZone: { TimeZone(secondsFromGMT: -8 * 3600)! },
                                 isEnabled: { self.enabled })
        core.present = { due, isNew in
            self.new.append(isNew)
            if self.screenIsFree { self.shown.append(due.map(\.text).joined(separator: "+")) }
            return self.screenIsFree
        }
        core.chime = { self.chimes += 1 }
        return core
    }

    func testSetTakesADelayOrALocalTimeAndSaysWhenItIsDue() throws {
        let store = try store(); defer { store.cleanup() }
        let core = core(store.defaults)
        XCTAssertEqual(try core.set(["text": "Tea", "in_seconds": 1200])["due"] as? String, "2026-12-23T02:20:00")
        XCTAssertEqual(try core.set(["text": "Call", "at": "2026-12-23T15:00:00"])["due"] as? String, "2026-12-23T15:00:00")
        XCTAssertEqual(try core.set(["text": "Late", "at": "2026-12-23T01:00:00"])["error"] as? String, "InThePast")
        let list = try XCTUnwrap(try core.list([:])["reminders"] as? [[String: Any]])
        XCTAssertEqual(list.map { $0["text"] as? String }, ["Tea", "Call"])
        let bad: [[String: Any]] = [
            [:], ["text": "Tea"], ["in_seconds": 5], ["text": " ", "in_seconds": 5], ["text": "Tea", "in_seconds": 0],
            ["text": "Tea", "in_seconds": "5"], ["text": "Tea", "in_seconds": 1.5], ["text": "Tea", "in_seconds": 99_999_999],
            ["text": "Tea", "in_seconds": 5, "at": "2026-12-23T15:00:00"],
            ["text": "Tea", "at": "2030-01-01T00:00:00"], ["text": "Tea", "in_seconds": 5, "repeat": "daily"]
        ]
        for args in bad { XCTAssertThrowsError(try core.set(args), "\(args)") }
        for at in ["3pm", "2026-12-23T15:00", "2026-12-23T15:00:00Z", "2027-02-31T15:00:00"] {
            XCTAssertEqual(try core.set(["text": "Tea", "at": at])["error"] as? String, "InvalidTime", at)
        }
        XCTAssertEqual(try core.set(["text": String(repeating: "茶", count: 70), "in_seconds": 5])["error"] as? String, "TextTooLong")
        XCTAssertEqual(core.pending.count, 2)
    }

    func testADueReminderSurvivesARestartUntilThePersonClosesIt() throws {
        let store = try store(); defer { store.cleanup() }
        let first = core(store.defaults)
        _ = try first.set(["text": "Tea", "in_seconds": 60])
        first.tick()
        XCTAssertEqual(shown, [])
        time += 3600
        first.tick(); first.tick()
        XCTAssertEqual(shown, ["Tea", "Tea"], "offered again until it is closed")
        XCTAssertEqual(chimes, 1)
        XCTAssertEqual(new, [true, false])
        let second = core(store.defaults)
        second.tick()
        XCTAssertEqual(shown.count, 3, "still there after a restart")
        second.done(second.pending.map(\.id))
        XCTAssertTrue(core(store.defaults).pending.isEmpty)
    }

    func testAnUnattendedReminderNeverHidesALaterOne() throws {
        let store = try store(); defer { store.cleanup() }
        let core = core(store.defaults)
        var babybearVisible = true
        core.present = { due, isNew in
            guard RemindersCore.mayShow(isNew: isNew, busy: !self.screenIsFree, babybearVisible: babybearVisible) else { return false }
            self.shown.append(due.map(\.text).joined(separator: "+"))
            return true
        }
        _ = try core.set(["text": "Second", "in_seconds": 1800])
        _ = try core.set(["text": "First", "in_seconds": 10])
        time += 60; screenIsFree = false
        core.tick()
        XCTAssertEqual(chimes, 0, "never during a turn")
        screenIsFree = true
        core.tick()
        babybearVisible = false
        core.tick()
        XCTAssertEqual(shown, ["First"], "hiding Babybear hides it")
        time += 1800
        core.tick(); core.tick()
        XCTAssertEqual(shown, ["First", "Second+First"], "a new one brings Babybear back, once")
        XCTAssertEqual(chimes, 2)
    }

    func testWaitIsShortEnoughForSleepAndClockChangesAndStopsWhenOff() throws {
        let store = try store(); defer { store.cleanup() }
        let core = core(store.defaults)
        XCTAssertNil(core.wait)
        _ = try core.set(["text": "Tea", "in_seconds": 600])
        XCTAssertEqual(core.wait, 30)
        time += 590
        XCTAssertEqual(core.wait, 10)
        time += 60
        XCTAssertEqual(core.wait, 5)
        _ = try core.set(["text": "Eggs", "in_seconds": 2])
        XCTAssertEqual(core.wait, 2, "an open reminder does not delay the next one")
        _ = try core.cancel(["id": 2])
        enabled = false
        XCTAssertNil(core.wait)
        core.tick()
        XCTAssertEqual(shown, [])
        XCTAssertEqual(core.pending.count, 1, "kept for when it is switched on again")
    }

    func testCancelTakesItOffTheScreenAndNeverReusesItsID() throws {
        let store = try store(); defer { store.cleanup() }
        let core = core(store.defaults)
        var withdrawn: [Int] = []
        core.withdraw = { withdrawn.append($0) }
        _ = try core.set(["text": "Tea", "in_seconds": 60])
        XCTAssertNotNil(try core.cancel(["id": 1])["cancelled"])
        XCTAssertEqual(withdrawn, [1])
        XCTAssertEqual(try core.cancel(["id": 1])["error"] as? String, "Unknown")
        XCTAssertThrowsError(try core.cancel([:]))
        XCTAssertEqual(try core.set(["text": "Tea", "in_seconds": 60])["id"] as? Int, 2)
    }

    func testWithTheRealBubble() throws {
        let store = try store(); defer { store.cleanup() }
        let core = core(store.defaults), presenter = ReplyPresenter()
        core.present = { due, _ in presenter.remind(due.map(\.text).joined(separator: "\n"), ids: due.map(\.id)) }
        core.withdraw = { presenter.withdrawReminder($0) }
        presenter.onRemindersDismissed = { core.done($0) }
        _ = try core.set(["text": "Tea", "in_seconds": 10])
        _ = try core.set(["text": "Call", "in_seconds": 20])
        _ = try core.set(["text": "Later", "in_seconds": 600])
        time += 15
        core.tick(); XCTAssertEqual(presenter.visibleText, "Tea")
        time += 15
        core.tick(); XCTAssertEqual(presenter.visibleText, "Call\nTea")
        presenter.clear()
        presenter.notice("Not sent."); core.tick(); XCTAssertEqual(presenter.visibleText, "Not sent.")
        presenter.clear(); core.tick(); XCTAssertEqual(presenter.visibleText, "Call\nTea")
        enabled = false; core.enabledChanged()
        XCTAssertNil(presenter.visibleText)
        XCTAssertEqual(core.pending.count, 3, "switching off closes nothing")
        enabled = true; core.enabledChanged(); core.tick()
        _ = try core.cancel(["id": 1])
        core.tick(); XCTAssertEqual(presenter.visibleText, "Call")
        presenter.dismiss(); core.tick()
        XCTAssertNil(presenter.visibleText); XCTAssertEqual(core.pending.map(\.text), ["Later"])
    }

    func testThereIsALimit() throws {
        let store = try store(); defer { store.cleanup() }
        let core = core(store.defaults)
        for _ in 0..<RemindersCore.maxPending { XCTAssertNil(try core.set(["text": "Tea", "in_seconds": 60])["error"]) }
        XCTAssertEqual(try core.set(["text": "Tea", "in_seconds": 60])["error"] as? String, "TooMany")
    }
}
