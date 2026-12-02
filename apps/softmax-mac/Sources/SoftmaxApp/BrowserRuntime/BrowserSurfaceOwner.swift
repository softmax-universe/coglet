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
        mailbox.setHandlers(.init(
            wake: { [weak self] in Task { await self?.drain() } },
            fence: { [adapter, lane, weak mailbox] fence in
                switch fence {
                case .stopAll:
                    // Never queue Kill behind the action/consent it revokes.
                    let killed = Task { await adapter.kill(reason: "runtime_kill", emitEvent: false) }
                    lane.submit { await killed.value }
                case .endTask(let owner):
                    lane.submit {
                        // Failed cleanup retains custody and blocks a successor
                        // begin. Reconnection may make cleanup possible again.
                        while !(await adapter.endTask(cogletID: owner)) {
                            try? await Task.sleep(for: .milliseconds(250))
                        }
                        mailbox?.didEndTask(owner: owner)
                    }
                }
            }))
        lane.submit { [adapter, mailbox] in
            await adapter.setEventHandler { [weak mailbox] operation, payload in
                guard let mailbox, let bytes = try? CogletTypes.CBORCodec.encodeProfile(payload) else { return }
                mailbox.observe(operation: operation, payload: bytes)
            }
        }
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
        let (mailbox, adapter, pump) = lock.withLock {
            let previous = (self.mailbox, self.adapter, self.pump)
            self.mailbox = nil; self.adapter = nil; self.pump = nil
            return previous
        }
        pump?.cancel()
        mailbox?.retire()
        mailbox?.setHandlers(nil)
        if let adapter { lane.submit { await adapter.setEventHandler(nil) } }
    }

    private func drain() async {
        let (mailbox, adapter) = lock.withLock { (self.mailbox, self.adapter) }
        guard let mailbox, let adapter, let next = mailbox.nextRunnable() else { return }
        let command = next.command
        let startsTask = next.startsTask
        let task = lane.submit {
            let result = await Self.execute(command, startsTask: startsTask, adapter: adapter)
            // Do not retire the running slot until the final native read has
            // returned: no later task may overtake this effect's bookkeeping.
            if command.isCurrent, !Task.isCancelled {
                await Self.publishTabs(adapter: adapter, mailbox: mailbox, owner: command.owner)
            }
            mailbox.finish(command, result)
        }
        mailbox.attach(task: task, to: command)
    }

    private static func execute(_ command: BrowserSurfaceCommand, startsTask: Bool,
                                adapter: BrowserBridgeAdapter) async -> BrowserSurfaceResult {
        guard command.isCurrent, !Task.isCancelled else { return .cancelled }
        do {
            if startsTask { try await adapter.beginTask(cogletID: command.owner, label: command.taskLabel) }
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

    private static func publishTabs(adapter: BrowserBridgeAdapter, mailbox: BrowserSurfaceMailbox, owner: String) async {
        do {
            let tabs = try await adapter.handle("browser.tabs", args: .map([]), cogletID: owner)
            _ = mailbox.publishTabs(try CogletTypes.CBORCodec.encodeProfile(tabs))
        } catch {
            // A disconnected extension leaves the cache untouched so a still-fresh copy can be read.
        }
    }
}
