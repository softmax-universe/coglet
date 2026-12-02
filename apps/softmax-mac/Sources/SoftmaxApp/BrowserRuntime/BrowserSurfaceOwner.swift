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

    func attach(mailbox: BrowserSurfaceMailbox, adapter: BrowserBridgeAdapter) {
        detach()
        lock.withLock {
            self.mailbox = mailbox
            self.adapter = adapter
        }
        // Route Stop immediately, including while the old incarnation is
        // cleaning up. The adapter's relay is lock-protected and nonisolated.
        adapter.setEventHandler { [weak self, weak adapter] operation, payload in
            guard let self, let adapter,
                  let bytes = try? CogletTypes.CBORCodec.encodeProfile(payload) else { return }
            let current = self.lock.withLock { self.adapter === adapter ? self.mailbox : nil }
            current?.observe(operation: operation, payload: bytes)
        }
        mailbox.setHandlers(.init(
            wake: { [weak self] in Task { await self?.drain() } },
            fence: { [adapter, lane, weak mailbox] fence in
                switch fence {
                case .stopAll:
                    // Never queue Kill behind the action/consent it revokes.
                    let killed = Task { await adapter.kill(reason: "runtime_kill", emitEvent: false) }
                    lane.submit { await killed.value }
                case .endTask(let owner):
                    let killed = Task { await adapter.kill(reason: "runtime_kill", emitEvent: false) }
                    lane.submit { [weak mailbox] in
                        await killed.value
                        // Failed cleanup retains custody and blocks a successor
                        // begin. Bound retries: a disconnected adapter must not
                        // retain this lane forever. A later begin retries the
                        // adapter's retained custody before sending task.begin.
                        for attempt in 0..<2 {
                            if await adapter.endTask(cogletID: owner) {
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
            self.mailbox = nil; self.adapter = nil; self.pump = nil
            return previous
        }
        pump?.cancel()
        mailbox?.retire()
        mailbox?.setHandlers(nil)

    }

    private func drain() async {
        let (mailbox, adapter) = lock.withLock { (self.mailbox, self.adapter) }
        guard let mailbox, let adapter, let next = mailbox.nextRunnable() else { return }
        let command = next.command
        let startsTask = next.startsTask
        let turn = mailbox.turnGeneration
        let task = lane.submit {
            let result = await Self.execute(command, startsTask: startsTask, adapter: adapter, mailbox: mailbox)
            let publish = command.isCurrent && !Task.isCancelled
            // Report the operation before an optional cache refresh. The lane
            // still orders that refresh before later cleanup/begin work.
            mailbox.finish(command, result)
            if publish {
                await Self.publishTabs(adapter: adapter, mailbox: mailbox, owner: command.owner, turn: turn)
            }
        }
        mailbox.attach(task: task, to: command)
    }

    private static func execute(_ command: BrowserSurfaceCommand, startsTask: Bool,
                                adapter: BrowserBridgeAdapter, mailbox: BrowserSurfaceMailbox) async -> BrowserSurfaceResult {
        guard command.isCurrent, !Task.isCancelled else { return .cancelled }
        do {
            if startsTask {
                do { try await adapter.beginTask(cogletID: command.owner, label: command.taskLabel) }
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
                                                 taskLabel: command.taskLabel, authorized: { command.isCurrent })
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

    private static func publishTabs(adapter: BrowserBridgeAdapter, mailbox: BrowserSurfaceMailbox, owner: String, turn: UInt64) async {
        do {
            let tabs = try await adapter.handle("browser.tabs", args: .map([]), cogletID: owner)
            _ = mailbox.publishTabs(try CogletTypes.CBORCodec.encodeProfile(tabs), expectedTurn: turn)
        } catch {
            // A disconnected extension leaves the cache untouched so a still-fresh copy can be read.
        }
    }
}
