import Foundation
import XCTest
import CogletSurface
import CogletTypes
import SoftmaxCore
@testable import SoftmaxRuntime

/// Native admission only: no browser, provider or installed-consumer claim.
final class BrowserExpectedLifetimeTests: XCTestCase {
    private func mailbox(scheduler: String? = nil) throws -> BrowserSurfaceMailbox {
        let mailbox = BrowserSurfaceMailbox(schedulerTaskID: scheduler, clock: { 1_000 })
        try mailbox.activate(incarnation: 1, epoch: 3,
            grant: BrowserSurfaceGrant(owner: "o", operations: ["browser.keep"], expires: 10_000_000))
        return mailbox
    }
    private func enqueue(_ mailbox: BrowserSurfaceMailbox, _ token: BrowserTaskLifetime?) throws {
        try mailbox.enqueue(owner: "o", id: "original", operation: "browser.keep", args: [0xa0],
                            taskLabel: nil, epoch: 3, deadline: 5_000_000, expectedLifetime: token)
    }
    private var action: CBORValue {
        .map([.init("coglet", .text("o")), .init("capability", .text("browser.keep")),
              .init("id", .text(String(repeating: "a", count: 32))),
              .init("deadline", .unsigned(5_000_000)),
              .init("args", .map([.init("tab_id", .unsigned(1)), .init("why", .text("result"))]))])
    }
    private func stale(_ body: () throws -> Void, file: StaticString = #filePath, line: UInt = #line) {
        XCTAssertThrowsError(try body(), file: file, line: line) {
            XCTAssertEqual($0 as? BrowserSurfaceMailboxError, .staleLifetime, file: file, line: line)
        }
    }

    func testForeignCapabilityWithEqualSchedulerIdentityAndTurnIsStale() throws {
        let first = try mailbox(scheduler: "same"), second = try mailbox(scheduler: "same")
        XCTAssertEqual(first.taskLifetime.schedulerTaskID, second.taskLifetime.schedulerTaskID)
        XCTAssertEqual(first.turnGeneration, second.turnGeneration)
        stale { try enqueue(first, second.taskLifetime) }
        XCTAssertNil(first.nextRunnable())
        XCTAssertTrue(first.drainReceipts().isEmpty)
    }

    func testStoppedTerminalAndRetiredLifetimesAreStale() throws {
        let stopped = try mailbox(), token = stopped.taskLifetime
        stopped.observe(operation: "browser.stopped", payload: [0xa0])
        stale { try enqueue(stopped, token) }
        let ended = try mailbox(), terminal = ended.taskLifetime
        XCTAssertEqual(ended.terminal(terminal), .acknowledged)
        stale { try enqueue(ended, terminal) }
        let retired = try mailbox(), old = retired.taskLifetime
        retired.retire()
        stale { try enqueue(retired, old) }
        XCTAssertEqual(BrowserSurfaceMailboxError.staleLifetime.code, "unavailable")
    }

    func testStopAndOpenTurnBetweenCallerCheckAndEnqueueCannotRetarget() throws {
        let mailbox = try mailbox(), original = mailbox.taskLifetime
        let checked = DispatchSemaphore(value: 0), resume = DispatchSemaphore(value: 0)
        let done = expectation(description: "retained producer refused")
        DispatchQueue.global().async {
            XCTAssertTrue(original.isInputCurrent)
            checked.signal()
            guard resume.wait(timeout: .now() + 5) == .success else { XCTFail("producer timeout"); done.fulfill(); return }
            do {
                try mailbox.enqueue(owner: "o", id: "old", operation: "browser.keep",
                    args: [0xa0], taskLabel: nil, epoch: 3, deadline: 5_000_000, expectedLifetime: original)
                XCTFail("stale producer admitted")
            } catch {
                XCTAssertEqual(error as? BrowserSurfaceMailboxError, .staleLifetime)
            }
            done.fulfill()
        }
        XCTAssertEqual(checked.wait(timeout: .now() + 5), .success)
        mailbox.observe(operation: "browser.stopped", payload: [0xa0])
        mailbox.openTurn()
        let successor = mailbox.taskLifetime
        XCTAssertFalse(successor === original)
        let woke = expectation(description: "stale work must not wake")
        woke.isInverted = true
        mailbox.setHandlers(.init(wake: { woke.fulfill() }, fence: { _ in }))
        resume.signal()
        wait(for: [done], timeout: 5)
        wait(for: [woke], timeout: 0.05)
        XCTAssertNil(mailbox.nextRunnable())
        XCTAssertTrue(mailbox.drainReceipts().isEmpty)
        mailbox.setHandlers(nil)
        try enqueue(mailbox, successor)
        XCTAssertEqual(mailbox.nextRunnable()?.command.taskID, successor.taskID)
    }

    func testSynchronousWakeBeforeReturnUsesOnlyExpectedLifetime() throws {
        let mailbox = try mailbox(), original = mailbox.taskLifetime
        let woke = expectation(description: "synchronous execution")
        mailbox.setHandlers(.init(wake: {
            guard let run = mailbox.nextRunnable() else { XCTFail("missing command"); return }
            XCTAssertEqual(run.command.taskID, original.taskID)
            XCTAssertEqual(run.command.turnGeneration, mailbox.turnGeneration)
            XCTAssertTrue(run.command.isCurrent)
            mailbox.finish(run.command, .succeeded([0xa0]))
            woke.fulfill()
        }, fence: { _ in }))
        try enqueue(mailbox, original)
        // Receipt already exists when enqueue returns: post-checks are too late.
        XCTAssertEqual(mailbox.drainReceipts().map(\.result), [.succeeded([0xa0])])
        wait(for: [woke], timeout: 1)
        mailbox.setHandlers(nil)
        mailbox.openTurn()
        stale { try enqueue(mailbox, original) }
    }

    func testConcurrentStopOpenTurnAndEnqueueNeverStartsAsSuccessor() throws {
        for _ in 0..<64 {
            let mailbox = try mailbox(), original = mailbox.taskLifetime
            let group = DispatchGroup()
            mailbox.setHandlers(.init(wake: {
                if let run = mailbox.nextRunnable() {
                    // If admission wins it can start only as the original task.
                    XCTAssertEqual(run.command.taskID, original.taskID)
                    mailbox.finish(run.command, .succeeded([0xa0]))
                }
            }, fence: { _ in }))
            group.enter()
            DispatchQueue.global().async {
                defer { group.leave() }
                do {
                    try mailbox.enqueue(owner: "o", id: "race", operation: "browser.keep", args: [0xa0],
                        taskLabel: nil, epoch: 3, deadline: 5_000_000, expectedLifetime: original)
                } catch { XCTAssertEqual(error as? BrowserSurfaceMailboxError, .staleLifetime) }
            }
            group.enter()
            DispatchQueue.global().async {
                mailbox.observe(operation: "browser.stopped", payload: [0xa0])
                mailbox.openTurn()
                group.leave()
            }
            XCTAssertEqual(group.wait(timeout: .now() + 5), .success)
            XCTAssertNil(mailbox.nextRunnable())
            mailbox.setHandlers(nil)
        }
    }

    func testBackendForwardsOriginalCapabilityAndLegacyBeginKeepsCurrentTurnBehavior() throws {
        let mailbox = try mailbox(), original = mailbox.taskLifetime
        let backend = BrowserSurfaceBackend(mailbox: mailbox)
        mailbox.openTurn()
        XCTAssertThrowsError(try backend.begin(action: action, epoch: 3, now: 1_000, expectedLifetime: original)) {
            XCTAssertEqual(($0 as? NativeSurfaceError)?.code, "unavailable")
        }
        XCTAssertNil(mailbox.nextRunnable())
        XCTAssertNil(try backend.begin(action: action, epoch: 3, now: 1_000, expectedLifetime: mailbox.taskLifetime))
        let current = try XCTUnwrap(mailbox.nextRunnable())
        XCTAssertEqual(current.command.taskID, mailbox.taskLifetime.taskID)
        mailbox.finish(current.command, .succeeded([0xa0]))
        _ = mailbox.drainReceipts()
        mailbox.openTurn()
        // The existing native cleanup barrier must still be acknowledged.
        XCTAssertNil(try backend.begin(action: action, epoch: 3, now: 1_000))
        XCTAssertNil(mailbox.nextRunnable())
        mailbox.didEndTask(owner: current.command.taskID)
        XCTAssertEqual(mailbox.nextRunnable()?.command.taskID, mailbox.taskLifetime.taskID)
    }
}
