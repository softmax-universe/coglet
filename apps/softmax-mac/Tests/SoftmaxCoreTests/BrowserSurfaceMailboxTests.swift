import XCTest
@testable import SoftmaxCore

private final class MailboxTestClock: @unchecked Sendable {
    private let lock = NSLock()
    private var value: UInt64 = 1_000
    var now: UInt64 { lock.lock(); defer { lock.unlock() }; return value }
    func advance(_ micros: UInt64) { lock.lock(); value += micros; lock.unlock() }
    func set(_ micros: UInt64) { lock.lock(); value = micros; lock.unlock() }
}

private final class MailboxFenceLog: @unchecked Sendable {
    private let lock = NSLock()
    private var fences: [BrowserSurfaceFence] = []
    private var wakes = 0
    func record(_ fence: BrowserSurfaceFence) { lock.lock(); fences.append(fence); lock.unlock() }
    func wake() { lock.lock(); wakes += 1; lock.unlock() }
    var all: [BrowserSurfaceFence] { lock.lock(); defer { lock.unlock() }; return fences }
    var wakeCount: Int { lock.lock(); defer { lock.unlock() }; return wakes }
}

final class BrowserSurfaceMailboxTests: XCTestCase {
    func testScheduledStreamSupersessionCannotLendOldOutputANewTaskToken() throws {
        let box = BrowserSurfaceMailbox(schedulerTaskID: "scheduler-task", attempt: 3)
        try box.activate(incarnation: 1, epoch: 7,
            grant: .init(owner: owner, operations: control, expires: UInt64.max))
        let original = box.taskLifetime
        box.openTurn()
        XCTAssertTrue(box.taskLifetime === original, "scheduled streams never rotate into local successor authority")
        XCTAssertThrowsError(try enqueue(box, "delayed-old-guest-output"))
        XCTAssertEqual(box.terminal(original), .rejected, "next-input supersession already revoked this attempt")
        box.openTurn()
        XCTAssertThrowsError(try enqueue(box, "still-revoked"))
    }

    func testNativeSchedulerTerminalCapabilityAndExactCleanupAcknowledgement() throws {
        let (mailbox, _, log) = try make()
        let lifetime = mailbox.taskLifetime
        XCTAssertNotEqual(lifetime.taskID, owner)
        try enqueue(mailbox, "running")
        let command = try XCTUnwrap(mailbox.nextRunnable()).command
        XCTAssertEqual(command.taskID, lifetime.taskID)
        try enqueue(mailbox, "queued")
        XCTAssertEqual(mailbox.terminal(lifetime), .pending)
        XCTAssertFalse(command.isCurrent)
        XCTAssertThrowsError(try enqueue(mailbox, "after-terminal"))
        XCTAssertThrowsError(try mailbox.admitTaskInput(lifetime))
        XCTAssertEqual(mailbox.terminal(lifetime), .pending)
        XCTAssertEqual(log.all.count, 1, "replayed terminal must not issue another Kill/end")
        mailbox.didEndTask(owner: owner)
        XCTAssertEqual(mailbox.terminal(lifetime), .pending, "coglet identity is not a cleanup ticket")
        mailbox.didEndTask(owner: lifetime.taskID)
        XCTAssertEqual(mailbox.terminal(lifetime), .acknowledged)
        mailbox.openTurn()
        let next = mailbox.taskLifetime
        XCTAssertNotEqual(next.taskID, lifetime.taskID)
        XCTAssertEqual(mailbox.terminal(lifetime), .acknowledged)
        XCTAssertNoThrow(try enqueue(mailbox, "successor"))
        let (foreign, _, _) = try make()
        XCTAssertEqual(foreign.terminal(next), .rejected)
        mailbox.openTurn()
        XCTAssertEqual(mailbox.terminal(next), .rejected, "superseded, never-submitted terminal is stale")
    }

    func testHostSchedulerIdentityIsNativeOnlyAndFreshAcrossMailboxIncarnations() throws {
        let a = BrowserSurfaceMailbox(schedulerTaskID: "factory-task", attempt: 7)
        let b = BrowserSurfaceMailbox(schedulerTaskID: "factory-task", attempt: 8)
        for box in [a, b] {
            try box.activate(incarnation: 1, epoch: 7,
                grant: .init(owner: owner, operations: control, expires: UInt64.max))
        }
        XCTAssertEqual(a.taskLifetime.schedulerTaskID, "factory-task")
        XCTAssertEqual(a.taskLifetime.attempt, 7)
        XCTAssertNotEqual(a.taskLifetime.taskID, b.taskLifetime.taskID)
        XCTAssertEqual(b.terminal(a.taskLifetime), .rejected)
        XCTAssertNoThrow(try a.admitTaskInput(a.taskLifetime))
        XCTAssertEqual(a.terminal(a.taskLifetime), .acknowledged, "no acquired tabs means no cleanup debt")
        XCTAssertThrowsError(try a.admitTaskInput(a.taskLifetime))
    }

    private let owner = "coglet-a"
    private let control: Set<String> = ["browser.open", "browser.snapshot", "browser.keep", "browser.close", "browser.extract"]

    private func make(operations: Set<String>? = nil, expires: UInt64 = 10_000_000, epoch: UInt64 = 7)
        throws -> (BrowserSurfaceMailbox, MailboxTestClock, MailboxFenceLog) {
        let clock = MailboxTestClock(), log = MailboxFenceLog()
        let mailbox = BrowserSurfaceMailbox(clock: { clock.now })
        mailbox.setHandlers(.init(wake: { log.wake() }, fence: { log.record($0) }))
        try mailbox.activate(incarnation: 1, epoch: epoch,
            grant: BrowserSurfaceGrant(owner: owner, operations: operations ?? control, expires: expires))
        return (mailbox, clock, log)
    }
    private func enqueue(_ mailbox: BrowserSurfaceMailbox, _ id: String, _ operation: String = "browser.snapshot",
                         deadline: UInt64 = 5_000_000, epoch: UInt64 = 7, label: String? = nil) throws {
        try mailbox.enqueue(owner: owner, id: id, operation: operation, args: [0xa0], taskLabel: label, epoch: epoch, deadline: deadline)
    }

    func testWaitingObservationPhaseFencesCopiedAndQueuedCallbacksWithinSameTurn() throws {
        let (mailbox, _, _) = try make()
        let turn = mailbox.turnGeneration
        let execution = mailbox.rotateObservation()
        let copied = { mailbox.observe(operation: "browser.navigated", payload: [0xa0],
                                       expectedTurn: turn, expectedObservation: execution) }
        copied()
        let waiting = mailbox.rotateObservation()
        XCTAssertTrue(mailbox.drainEvents().isEmpty, "phase transition drops queued execution observations")
        copied()
        XCTAssertTrue(mailbox.drainEvents().isEmpty, "already copied execution callback cannot become waiting observation")
        mailbox.observe(operation: "browser.navigated", payload: [0xa0], expectedTurn: turn, expectedObservation: waiting)
        XCTAssertEqual(mailbox.drainEvents().map(\.operation), ["browser.navigated"])
        let resumed = mailbox.rotateObservation()
        XCTAssertNotEqual(waiting, resumed)
        mailbox.observe(operation: "browser.navigated", payload: [0xa0], expectedTurn: turn, expectedObservation: waiting)
        XCTAssertTrue(mailbox.drainEvents().isEmpty)
        mailbox.observe(operation: "browser.stopped", payload: [0xa0], expectedTurn: turn, expectedObservation: execution)
        XCTAssertTrue(mailbox.isControlClosed, "Stop is never scoped to an observation phase")
    }

    func testWaitingNavigationAdmissionAndQueuedDeliveryRequireUnexpiredGrant() throws {
        let (mailbox, clock, _) = try make(expires: 2_000)
        let turn = mailbox.turnGeneration
        mailbox.observe(operation: "browser.navigated", payload: [0xa0], expectedTurn: turn)
        clock.set(2_000)
        XCTAssertTrue(mailbox.drainEvents().isEmpty, "expiry also revokes queued observations")
        mailbox.observe(operation: "browser.navigated", payload: [0xa0], expectedTurn: turn)
        XCTAssertTrue(mailbox.drainEvents().isEmpty, "expiry prevents new observations")
    }

    func testWaitingObservationArmingRequiresLiveTurnAndGrant() throws {
        let (mailbox, clock, _) = try make(expires: 2_000)
        let turn = mailbox.turnGeneration
        XCTAssertTrue(mailbox.allowsObservation(expectedTurn: turn))
        XCTAssertFalse(mailbox.allowsObservation(expectedTurn: turn + 1))
        clock.set(2_000)
        XCTAssertFalse(mailbox.allowsObservation(expectedTurn: turn))
        let (stopped, _, _) = try make()
        stopped.observe(operation: "browser.stopped", payload: [0xa0])
        XCTAssertFalse(stopped.allowsObservation(expectedTurn: stopped.turnGeneration))
        let (retired, _, _) = try make()
        retired.retire()
        XCTAssertFalse(retired.allowsObservation(expectedTurn: retired.turnGeneration))
    }

    func testFIFOOneAtATimeAndTaskStartsOnce() throws {
        let (mailbox, _, log) = try make()
        try enqueue(mailbox, "a", "browser.open", label: "Shop")
        try enqueue(mailbox, "b")
        XCTAssertEqual(log.wakeCount, 2)
        let first = try XCTUnwrap(mailbox.nextRunnable())
        XCTAssertEqual(first.command.id, "a"); XCTAssertEqual(first.command.taskLabel, "Shop"); XCTAssertTrue(first.startsTask)
        XCTAssertNil(mailbox.nextRunnable(), "a second effect must not interleave with a running one")
        mailbox.finish(first.command, .succeeded([0xa0]))
        let second = try XCTUnwrap(mailbox.nextRunnable())
        XCTAssertEqual(second.command.id, "b"); XCTAssertFalse(second.startsTask)
        mailbox.finish(second.command, .cancelled)
        let receipts = mailbox.drainReceipts()
        XCTAssertEqual(receipts.map(\.id), ["a", "b"])
        XCTAssertEqual(receipts.first?.result, .succeeded([0xa0]))
        XCTAssertEqual(receipts.last?.result, .cancelled)
        XCTAssertTrue(mailbox.drainReceipts().isEmpty, "exactly one receipt per command")
    }

    func testAdmissionIsExactAndClosed() throws {
        let (mailbox, _, _) = try make()
        XCTAssertThrowsError(try mailbox.admit(owner: owner, operation: "browser.eval")) { XCTAssertEqual($0 as? BrowserSurfaceMailboxError, .permissionDenied) }
        XCTAssertThrowsError(try mailbox.admit(owner: owner, operation: "browser.commit"), "sensitive op is not granted") { XCTAssertEqual($0 as? BrowserSurfaceMailboxError, .permissionDenied) }
        XCTAssertThrowsError(try mailbox.admit(owner: "other", operation: "browser.snapshot")) { XCTAssertEqual($0 as? BrowserSurfaceMailboxError, .permissionDenied) }
        XCTAssertThrowsError(try mailbox.admit(owner: owner, operation: "browser.tabs"), "reads never enter the action mailbox")
        XCTAssertNoThrow(try mailbox.admit(owner: owner, operation: "browser.snapshot"))
        XCTAssertThrowsError(try enqueue(mailbox, "x", epoch: 6)) { XCTAssertEqual($0 as? BrowserSurfaceMailboxError, .unavailable) }
        XCTAssertThrowsError(try enqueue(mailbox, "x", deadline: 500)) { XCTAssertEqual($0 as? BrowserSurfaceMailboxError, .permissionDenied) }
        for index in 0..<BrowserSurfaceMailbox.maxPending { try enqueue(mailbox, "q\(index)") }
        XCTAssertThrowsError(try mailbox.admit(owner: owner, operation: "browser.snapshot")) { XCTAssertEqual($0 as? BrowserSurfaceMailboxError, .resourceExhausted) }
        XCTAssertThrowsError(try enqueue(mailbox, "over")) { XCTAssertEqual($0 as? BrowserSurfaceMailboxError, .resourceExhausted) }
    }

    func testCommitRequiresItsOwnGrantButMailboxNeverWaivesConsent() throws {
        let (mailbox, _, _) = try make(operations: control.union(["browser.commit"]))
        XCTAssertNoThrow(try enqueue(mailbox, "c", "browser.commit"))
        let run = try XCTUnwrap(mailbox.nextRunnable())
        // The only thing the mailbox offers is bytes to hand to the adapter; there is
        // no approval, preapproval or consent-state API on the command.
        XCTAssertEqual(run.command.operation, "browser.commit")
        XCTAssertTrue(run.command.isCurrent)
    }

    func testStopFencesQueuedAndCancelsRunningAndNotifiesOnce() throws {
        let (mailbox, _, log) = try make()
        try enqueue(mailbox, "a"); try enqueue(mailbox, "b")
        let running = try XCTUnwrap(mailbox.nextRunnable()).command
        let task = Task { _ = try? await Task.sleep(nanoseconds: 5_000_000_000) }
        mailbox.attach(task: task, to: running)
        XCTAssertTrue(running.isCurrent)
        mailbox.stop(); mailbox.stop()
        XCTAssertFalse(running.isCurrent, "a Kill that lands during consent must not be followed by an effect")
        XCTAssertEqual(log.all, [.stopAll, .endTask(owner: running.taskID, turn: mailbox.turnGeneration)], "one stop, one task end")
        XCTAssertNil(mailbox.nextRunnable())
        // Queued work is cancelled; the entered effect reports its own actual result.
        let first = mailbox.drainReceipts()
        XCTAssertEqual(first.map(\.id), ["b"]); XCTAssertEqual(first.first?.result, .cancelled)
        mailbox.finish(running, .failed(code: "cancelled"))
        XCTAssertEqual(mailbox.drainReceipts().map(\.id), ["a"])
        XCTAssertThrowsError(try enqueue(mailbox, "late"))
        XCTAssertThrowsError(try mailbox.activate(incarnation: 2, epoch: 8,
            grant: BrowserSurfaceGrant(owner: owner, operations: control, expires: 10_000_000)), "stop is terminal after activation")
        task.cancel()
    }

    func testAttachAfterFenceCancelsTaskImmediately() async throws {
        let (mailbox, _, _) = try make()
        try enqueue(mailbox, "a")
        let command = try XCTUnwrap(mailbox.nextRunnable()).command
        mailbox.stop()
        let cancelled = expectation(description: "task cancelled")
        let task = Task { while !Task.isCancelled { try? await Task.sleep(nanoseconds: 1_000_000) }; cancelled.fulfill() }
        mailbox.attach(task: task, to: command)
        await fulfillment(of: [cancelled], timeout: 2)
    }

    func testToolbarStopClosesControlUntilNextTurn() throws {
        let (mailbox, _, log) = try make()
        try enqueue(mailbox, "a"); try enqueue(mailbox, "b")
        let running = try XCTUnwrap(mailbox.nextRunnable()).command
        mailbox.observe(operation: "browser.stopped", payload: [0xa1])
        XCTAssertTrue(mailbox.isControlClosed)
        XCTAssertFalse(running.isCurrent)
        XCTAssertNil(mailbox.nextRunnable())
        XCTAssertThrowsError(try mailbox.admit(owner: owner, operation: "browser.snapshot")) { XCTAssertEqual($0 as? BrowserSurfaceMailboxError, .permissionDenied) }
        XCTAssertThrowsError(try enqueue(mailbox, "c"))
        XCTAssertEqual(mailbox.drainReceipts().map(\.id), ["b"], "queued work behind the Stop never starts")
        XCTAssertEqual(mailbox.drainEvents().map(\.operation), ["browser.stopped"])
        XCTAssertTrue(log.all.isEmpty, "a person's Stop is not a runtime stop; the incarnation stays alive")
        mailbox.openTurn()
        XCTAssertNoThrow(try enqueue(mailbox, "d"))
        XCTAssertFalse(running.isCurrent)
        mailbox.finish(running, .cancelled)
        XCTAssertNil(mailbox.nextRunnable(), "next turn must wait for old-task cleanup")
        XCTAssertEqual(log.all, [.endTask(owner: running.taskID, turn: mailbox.turnGeneration)])
        mailbox.didEndTask(owner: running.taskID)
        XCTAssertTrue(try XCTUnwrap(mailbox.nextRunnable()).startsTask)
    }

    func testEventsAreWhitelistedBoundedAndDroppedWhenInactive() throws {
        let (mailbox, _, _) = try make()
        mailbox.observe(operation: "browser.eval", payload: [0xa0])
        mailbox.observe(operation: "browser.navigated", payload: [UInt8](repeating: 0, count: BrowserSurfaceMailbox.maxEventPayloadBytes + 1), expectedTurn: mailbox.turnGeneration)
        XCTAssertTrue(mailbox.drainEvents().isEmpty)
        for _ in 0..<(BrowserSurfaceMailbox.maxEvents + 10) { mailbox.observe(operation: "browser.navigated", payload: [0xa0], expectedTurn: mailbox.turnGeneration) }
        XCTAssertEqual(mailbox.drainEvents().count, BrowserSurfaceMailbox.maxEvents)
        let inactive = BrowserSurfaceMailbox(clock: { 5 })
        inactive.observe(operation: "browser.navigated", payload: [0xa0])
        XCTAssertTrue(inactive.drainEvents().isEmpty)
    }

    func testNavigationCallbacksAndQueuedEventsCannotCrossTurnBoundary() throws {
        for reopen in [false, true] {
            let (mailbox, _, _) = try make()
            try enqueue(mailbox, "old")
            let command = try XCTUnwrap(mailbox.nextRunnable()).command
            let oldTurn = command.turnGeneration
            // Simulate a native callback copied by the relay before replacement.
            let copiedCallback = { mailbox.observe(operation: "browser.navigated", payload: [0xa0], expectedTurn: oldTurn) }
            copiedCallback()
            if reopen { mailbox.openTurn() } else { mailbox.endTasks() }
            XCTAssertTrue(mailbox.drainEvents().isEmpty, "queued navigation belongs to the ended turn")
            copiedCallback()
            mailbox.observe(operation: "browser.navigated", payload: [0xa0])
            XCTAssertTrue(mailbox.drainEvents().isEmpty, "old or unscoped callbacks cannot enter the new turn")
            XCTAssertNotEqual(oldTurn, mailbox.turnGeneration)
            XCTAssertEqual(command.turnGeneration, oldTurn, "commands pin admission generation, never resample")
            mailbox.observe(operation: "browser.navigated", payload: [0xa0], expectedTurn: mailbox.turnGeneration)
            XCTAssertEqual(mailbox.drainEvents().map(\.operation), ["browser.navigated"])
            mailbox.observe(operation: "browser.stopped", payload: [0xa0], expectedTurn: oldTurn)
            XCTAssertTrue(mailbox.isControlClosed, "Stop is global, even from an old relay callback")
            mailbox.observe(operation: "browser.navigated", payload: [0xa0], expectedTurn: mailbox.turnGeneration)
            XCTAssertEqual(mailbox.drainEvents().map(\.operation), ["browser.stopped"])
        }
    }

    func testDeadlineAndGrantExpiryFailBeforeAnyEffect() throws {
        let (mailbox, clock, _) = try make(expires: 4_000_000)
        try enqueue(mailbox, "a", deadline: 2_000_000)
        clock.advance(2_000_000)
        XCTAssertNil(mailbox.nextRunnable())
        let late = mailbox.drainReceipts()
        XCTAssertEqual(late.first?.result, .failed(code: "deadline_exceeded"))
        try enqueue(mailbox, "b", deadline: 3_500_000)
        clock.set(5_000_000)
        XCTAssertNil(mailbox.nextRunnable(), "expired grant")
        XCTAssertEqual(mailbox.drainReceipts().first?.result, .cancelled)
    }

    func testFailureCodesAreNormalizedToTheWireSet() throws {
        let (mailbox, _, _) = try make()
        try enqueue(mailbox, "a")
        let command = try XCTUnwrap(mailbox.nextRunnable()).command
        mailbox.finish(command, .failed(code: "unsupported"))
        XCTAssertEqual(mailbox.drainReceipts().first?.result, .failed(code: "unavailable"))
        XCTAssertEqual(BrowserSurfaceFailureCode.normalized("whatever"), "internal")
        XCTAssertEqual(BrowserSurfaceFailureCode.normalized("not_found"), "not_found")
    }

    func testTabsSnapshotIsBoundedAndExpires() throws {
        let (mailbox, clock, _) = try make()
        XCTAssertNil(mailbox.tabsSnapshot())
        XCTAssertFalse(mailbox.publishTabs([UInt8](repeating: 0, count: BrowserSurfaceMailbox.maxTabsBytes + 1)))
        XCTAssertTrue(mailbox.publishTabs([1, 2, 3]))
        XCTAssertEqual(mailbox.tabsSnapshot(), [1, 2, 3])
        clock.advance(BrowserSurfaceMailbox.tabsMaxAgeMicros + 1)
        XCTAssertNil(mailbox.tabsSnapshot(), "a stale list is unavailable, never presented as current")
        let turn = mailbox.turnGeneration
        XCTAssertTrue(mailbox.publishTabs([4], expectedTurn: turn))
        mailbox.endTasks()
        XCTAssertNil(mailbox.tabsSnapshot())
        XCTAssertFalse(mailbox.publishTabs([5], expectedTurn: turn), "late refresh from the ended turn cannot repopulate cache")
    }

    func testInitialTabsReadPrimesWithoutActionAndCoalescesMisses() throws {
        let (mailbox, _, _) = try make(operations: ["browser.tabs"])
        XCTAssertNil(try mailbox.readTabs(owner: owner))
        let token = try XCTUnwrap(mailbox.nextTabsRefresh())
        XCTAssertEqual(token.owner, owner)
        XCTAssertTrue(token.isCurrent)
        for _ in 0..<100 { XCTAssertNil(try mailbox.readTabs(owner: owner)) }
        XCTAssertNil(mailbox.nextTabsRefresh(), "at most one refresh in flight")
        XCTAssertNil(mailbox.nextRunnable(), "a read never reserves action/task control")
        mailbox.finishTabsRefresh(token, bytes: [0xa0])
        XCTAssertEqual(try mailbox.readTabs(owner: owner), [0xa0])
        XCTAssertFalse(token.isCurrent)
    }

    func testTabsReadRequiresExactOwnerAndReadGrantEvenWithCachedBytes() throws {
        let (mailbox, _, _) = try make()
        XCTAssertTrue(mailbox.publishTabs([0xa0]))
        XCTAssertThrowsError(try mailbox.readTabs(owner: owner))
        XCTAssertNil(mailbox.nextTabsRefresh())
        let (granted, _, _) = try make(operations: ["browser.tabs"])
        XCTAssertThrowsError(try granted.readTabs(owner: "other"))
        let token = try XCTUnwrap(granted.nextTabsRefresh())
        granted.finishTabsRefresh(token, bytes: [0xa0])
        XCTAssertThrowsError(try granted.readTabs(owner: "other"))
    }

    func testTabsRefreshFailureRetriesOnlyOnDemandAndIsRateBounded() throws {
        let (mailbox, clock, _) = try make(operations: ["browser.tabs"], expires: UInt64.max)
        let token = try XCTUnwrap(mailbox.nextTabsRefresh())
        mailbox.finishTabsRefresh(token, bytes: nil)
        clock.advance(BrowserSurfaceMailbox.tabsRefreshRetryMicros)
        XCTAssertNil(mailbox.nextTabsRefresh(), "failure does not create an idle polling loop")
        XCTAssertNil(try mailbox.readTabs(owner: owner))
        let retry = try XCTUnwrap(mailbox.nextTabsRefresh())
        mailbox.finishTabsRefresh(retry, bytes: nil)
        for _ in 0..<100 { XCTAssertNil(try mailbox.readTabs(owner: owner)) }
        XCTAssertNil(mailbox.nextTabsRefresh(), "read spam cannot amplify native requests")
        clock.advance(BrowserSurfaceMailbox.tabsRefreshRetryMicros)
        let success = try XCTUnwrap(mailbox.nextTabsRefresh())
        mailbox.finishTabsRefresh(success, bytes: [1])
        clock.advance(BrowserSurfaceMailbox.tabsMaxAgeMicros + 1)
        XCTAssertNil(try mailbox.readTabs(owner: owner))
        XCTAssertNotNil(mailbox.nextTabsRefresh(), "stale cache schedules a fresh fixed read")
    }

    func testTabsRefreshSupersededTurnCannotBlockOrPopulateNewTurn() throws {
        let (mailbox, clock, _) = try make(operations: ["browser.tabs"], expires: UInt64.max)
        let old = try XCTUnwrap(mailbox.nextTabsRefresh())
        mailbox.endTasks()
        XCTAssertFalse(old.isCurrent)
        XCTAssertNil(mailbox.nextTabsRefresh(), "retain one reservation until native completion")
        mailbox.finishTabsRefresh(old, bytes: [1])
        clock.advance(BrowserSurfaceMailbox.tabsRefreshRetryMicros)
        let next = try XCTUnwrap(mailbox.nextTabsRefresh())
        XCTAssertTrue(next.isCurrent)
        mailbox.finishTabsRefresh(old, bytes: [2])
        XCTAssertTrue(next.isCurrent, "old completion must not clear the current reservation")
        mailbox.finishTabsRefresh(next, bytes: [3])
        XCTAssertEqual(try mailbox.readTabs(owner: owner), [3])
    }

    func testTabsRefreshCannotPublishAcrossEndStopExpiryOrRetirement() throws {
        for fence in ["end", "stop", "expiry", "retire"] {
            let (mailbox, clock, _) = try make(operations: ["browser.tabs"], expires: 2_000_000)
            let token = try XCTUnwrap(mailbox.nextTabsRefresh())
            switch fence {
            case "end": mailbox.endTasks()
            case "stop": mailbox.observe(operation: "browser.stopped", payload: [0xa0])
            case "expiry": clock.set(2_000_001)
            default: mailbox.retire()
            }
            XCTAssertFalse(token.isCurrent, fence)
            mailbox.finishTabsRefresh(token, bytes: [1])
            XCTAssertNil(mailbox.tabsSnapshot(), fence)
        }
    }

    func testOwnerLocalCancelDoesNotRetireIncarnation() throws {
        let (mailbox, _, log) = try make()
        try enqueue(mailbox, "a"); try enqueue(mailbox, "b")
        mailbox.cancelPending(owner: "someone-else")
        XCTAssertTrue(mailbox.drainReceipts().isEmpty)
        mailbox.cancelPending(owner: owner)
        XCTAssertEqual(mailbox.drainReceipts().count, 2)
        XCTAssertTrue(log.all.isEmpty)
        XCTAssertNoThrow(try enqueue(mailbox, "c"))
    }

    func testEndTasksAsksNativeOwnerOncePerOwner() throws {
        let (mailbox, _, log) = try make()
        try enqueue(mailbox, "a")
        let command = try XCTUnwrap(mailbox.nextRunnable()).command
        mailbox.finish(command, .succeeded([0xa0]))
        let endedTurn = mailbox.turnGeneration + 1
        mailbox.endTasks(); mailbox.endTasks()
        XCTAssertEqual(log.all, [.endTask(owner: command.taskID, turn: endedTurn)])
        XCTAssertThrowsError(try enqueue(mailbox, "after-terminal"))
        mailbox.openTurn()
        try enqueue(mailbox, "b")
        XCTAssertNil(mailbox.nextRunnable(), "a new begin must wait for acknowledged native cleanup")
        mailbox.didEndTask(owner: "wrong-owner")
        XCTAssertNil(mailbox.nextRunnable())
        mailbox.didEndTask(owner: command.taskID)
        XCTAssertTrue(try XCTUnwrap(mailbox.nextRunnable()).startsTask, "a later action begins a fresh task")
    }

    func testEndTasksRevokesRunningConsentBeforeCancellationAndFencesQueuedWork() async throws {
        let (mailbox, _, _) = try make(operations: control.union(["browser.commit"]))
        try enqueue(mailbox, "consent", "browser.commit")
        try enqueue(mailbox, "old-queued")
        let command = try XCTUnwrap(mailbox.nextRunnable()).command
        let cancelled = expectation(description: "running task cancelled")
        let task = Task {
            while !Task.isCancelled { try? await Task.sleep(for: .milliseconds(1)) }
            XCTAssertFalse(command.isCurrent, "revocation must precede cancellation delivery")
            cancelled.fulfill()
        }
        mailbox.attach(task: task, to: command)
        mailbox.endTasks()
        XCTAssertFalse(command.isCurrent)
        mailbox.openTurn()
        XCTAssertFalse(command.isCurrent, "a new turn cannot resurrect an old command")
        await fulfillment(of: [cancelled], timeout: 2)
        XCTAssertEqual(mailbox.drainReceipts().map(\.id), ["old-queued"])
        try enqueue(mailbox, "new")
        mailbox.didEndTask(owner: command.taskID)
        XCTAssertNil(mailbox.nextRunnable(), "a non-cooperative entered effect retains its slot until it reports")
        mailbox.finish(command, .cancelled)
        XCTAssertEqual(mailbox.drainReceipts().map(\.id), ["consent"])
        XCTAssertEqual(try XCTUnwrap(mailbox.nextRunnable()).command.id, "new")
    }

    func testAttachAfterTaskEndCancelsAndAcknowledgementNeverReactivatesRetiredMailbox() async throws {
        let (mailbox, _, _) = try make()
        try enqueue(mailbox, "a")
        let command = try XCTUnwrap(mailbox.nextRunnable()).command
        mailbox.endTasks()
        let cancelled = expectation(description: "late task cancelled")
        let task = Task {
            while !Task.isCancelled { try? await Task.sleep(for: .milliseconds(1)) }
            cancelled.fulfill()
        }
        mailbox.attach(task: task, to: command)
        await fulfillment(of: [cancelled], timeout: 2)
        mailbox.retire()
        mailbox.didEndTask(owner: command.taskID)
        mailbox.openTurn()
        XCTAssertFalse(command.isCurrent)
        XCTAssertThrowsError(try enqueue(mailbox, "late"))
    }

    func testClockRollbackFencesFailClosed() throws {
        let (mailbox, clock, log) = try make()
        clock.set(500)
        XCTAssertNil(mailbox.nextRunnable())
        XCTAssertThrowsError(try enqueue(mailbox, "a"))
        mailbox.stop()
        XCTAssertEqual(log.all.first, .stopAll)
    }

    func testRetireBeforeActivationPermanentlyRefuses() {
        let mailbox = BrowserSurfaceMailbox(clock: { 5 })
        mailbox.retire()
        XCTAssertThrowsError(try mailbox.activate(incarnation: 1, epoch: 1,
            grant: BrowserSurfaceGrant(owner: "o", operations: ["browser.open"], expires: 100)))
    }
}
