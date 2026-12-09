import Foundation
import CogletTypes
import SoftmaxCore
#if canImport(SoftmaxBrowser)
import SoftmaxBrowser
#endif
#if canImport(SoftmaxBrowserKit)
import SoftmaxBrowserKit
#endif

/// Native executor for one browser mailbox incarnation. All begin/effect/end and
/// event-handler replacement work shares a lane; Kill bypasses it immediately.
/// The mailbox only fences authority. Consent stays in BrowserBridgeAdapter.
final class BrowserSurfaceOwner: @unchecked Sendable {
    private let lock = NSLock()
    private let lane = BrowserSurfaceExecutionLane()
    private var mailbox: BrowserSurfaceMailbox?
    private var adapter: BrowserBridgeAdapter?
    private var pump: Task<Void, Never>?
    private var observationScope: String?
    private var observationTurn: UInt64?

    /// Installed-browser startup captures this lease from BrowserBridgeService,
    /// never from opt-in state alone. Revoke/EOF fences the original child via
    /// the mailbox's immutable originalOwnerFence before native cleanup.
    func attach(mailbox: BrowserSurfaceMailbox, adapter: BrowserBridgeAdapter,
                authenticated lease: BrowserAuthenticatedRuntimeLease) throws {
        try lease.attach(fence: { [weak mailbox] in mailbox?.retire() }) {
            attach(mailbox: mailbox, adapter: adapter)
        }
    }

    func attach(mailbox: BrowserSurfaceMailbox, adapter: BrowserBridgeAdapter) {
        detach()
        // Route Stop immediately, including while the old incarnation is
        // cleaning up. The adapter's relay is lock-protected and nonisolated.
        // Publish ALL attachment state together. An old cancelled pump can
        // still enter drain(), but may never reserve a successor command with
        // an uninstalled/nil scope. Event callbacks wait on the same lock.
        lock.withLock {
          self.mailbox = mailbox
          self.adapter = adapter
          installObservationLocked(mailbox: mailbox, adapter: adapter, turn: mailbox.turnGeneration)
        }
        mailbox.setHandlers(.init(
            wake: { [weak self] in Task { await self?.drain() } },
            fence: { [adapter, lane, weak mailbox, weak self] fence in
                switch fence {
                case .stopAll:
                    // Never queue Kill behind the action/consent it revokes.
                    let killed = Task { await adapter.kill(reason: "runtime_kill", emitEvent: false) }
                    lane.submit { await killed.value }
                case .endTask(let owner, let turn):
                    let killed = Task { await adapter.kill(reason: "runtime_kill", emitEvent: false) }
                    lane.submit { [weak mailbox, weak self] in
                        await killed.value
                        // Task completion transfers only observation custody.
                        // Never relabel an obsolete completion for a newer turn
                        // or replacement mailbox while cleanup waited in lane.
                        let scope = self?.lock.withLock { () -> String? in
                            guard let self, let mailbox, self.mailbox === mailbox,
                                  self.adapter === adapter, mailbox.allowsObservation(expectedTurn: turn) else { return nil }
                            self.installObservationLocked(mailbox: mailbox, adapter: adapter, turn: mailbox.turnGeneration)
                            return self.observationScope
                        }
                        // Failed cleanup retains custody and blocks a successor
                        // begin. Bound retries: a disconnected adapter must not
                        // retain this lane forever. A later begin retries the
                        // adapter's retained custody before sending task.begin.
                        for attempt in 0..<2 {
                            if await adapter.endTask(cogletID: owner, taskID: owner, observationScope: scope) {
                                mailbox?.didEndTask(owner: owner)
                                return
                            }
                            if attempt == 0 { try? await Task.sleep(for: .milliseconds(250)) }
                        }
                        mailbox?.retire()
                    }
                }
            }))
        let newPump = Task.detached { [weak self] in
            while !Task.isCancelled {
                await self?.drain()
                try? await Task.sleep(for: .milliseconds(25))
            }
        }
        lock.withLock {
            if self.mailbox === mailbox { pump = newPump }
            else { newPump.cancel() }
        }
    }

    func detach() {
        let (mailbox, pump) = lock.withLock {
            let previous = (self.mailbox, self.pump)
            self.mailbox = nil; self.adapter = nil; self.pump = nil; self.observationScope = nil; self.observationTurn = nil
            return previous
        }
        pump?.cancel()
        mailbox?.retire()
        mailbox?.setHandlers(nil)

    }

    /// Caller holds the owner publication lock. The private random wire scope
    /// and the callback's native turn fence change together. Even a callback
    /// already copied by the relay must pass the mailbox's turn check.
    private func installObservationLocked(mailbox: BrowserSurfaceMailbox, adapter: BrowserBridgeAdapter, turn: UInt64) {
        let observation = mailbox.rotateObservation()
        observationScope = adapter.setEventHandler { [weak self, weak adapter, weak mailbox] operation, payload in
            guard let self, let adapter,
                  let bytes = try? CogletTypes.CBORCodec.encodeProfile(payload) else { return }
            let current = self.lock.withLock { self.adapter === adapter ? self.mailbox : nil }
            let target = operation == "browser.navigated" ? (current === mailbox ? mailbox : nil) : current
            target?.observe(operation: operation, payload: bytes, expectedTurn: turn, expectedObservation: observation)
        }
        observationTurn = turn
    }

    private func drain() async {
        let reservation = lock.withLock { () -> (BrowserSurfaceMailbox, BrowserBridgeAdapter,
            (command: BrowserSurfaceCommand, startsTask: Bool)?, String?)? in
            guard let mailbox = self.mailbox, let adapter = self.adapter else { return nil }
            let next = mailbox.nextRunnable()
            if let next, next.command.isCurrent, next.startsTask || observationTurn != next.command.turnGeneration {
                installObservationLocked(mailbox: mailbox, adapter: adapter, turn: next.command.turnGeneration)
            }
            return (mailbox, adapter, next, observationScope)
        }
        guard let (mailbox, adapter, next, scope) = reservation else { return }
        guard let next else {
            if let refresh = mailbox.nextTabsRefresh() {
                lane.submit {
                    guard refresh.isCurrent else { mailbox.finishTabsRefresh(refresh, bytes: nil); return }
                    var bytes: [UInt8]?
                    do {
                        let tabs = try await adapter.handle("browser.tabs", args: .map([]), cogletID: refresh.owner, taskID: refresh.taskID,
                                                            authorized: { refresh.isCurrent })
                        bytes = try CogletTypes.CBORCodec.encodeProfile(tabs)
                    } catch { /* A fixed-read failure does not Kill physical control. */ }
                    mailbox.finishTabsRefresh(refresh, bytes: bytes)
                }
            }
            return
        }
        let command = next.command
        let startsTask = next.startsTask
        let task = lane.submit {
            let result = await Self.execute(command, startsTask: startsTask, adapter: adapter, mailbox: mailbox, observationScope: scope)
            mailbox.finish(command, result)
        }
        mailbox.attach(task: task, to: command)
    }

    private static func execute(_ command: BrowserSurfaceCommand, startsTask: Bool,
                                adapter: BrowserBridgeAdapter, mailbox: BrowserSurfaceMailbox, observationScope: String?) async -> BrowserSurfaceResult {
        guard command.isCurrent, !Task.isCancelled else { return .cancelled }
        do {
            if startsTask {
                do { try await adapter.beginTask(cogletID: command.owner, label: command.taskLabel, taskID: command.taskID, observationScope: observationScope) }
                catch {
                    // nextRunnable already reserved the task start. No later
                    // command may skip begin after a failed/ambiguous start.
                    if command.isCurrent { mailbox.retire() }
                    throw error
                }
            }
            guard command.isCurrent, !Task.isCancelled else { return .cancelled }
            let args = try CogletTypes.CBORCodec.decodeProfile(command.args)
            let value = try await adapter.handle(command.operation, args: args, cogletID: command.owner,
                                                 taskLabel: command.taskLabel, taskID: command.taskID, observationScope: observationScope, authorized: { command.isCurrent })
            guard command.isCurrent else { return .cancelled }
            return .succeeded(try CogletTypes.CBORCodec.encodeProfile(value))
        } catch is CancellationError {
            return .cancelled
        } catch let error as BrowserBridgeError {
            return error.code == "cancelled" ? .cancelled : .failed(code: error.code)
        } catch {
            return .failed(code: "internal")
        }
    }

}
