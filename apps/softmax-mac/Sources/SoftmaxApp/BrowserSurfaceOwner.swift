import Foundation
import CogletTypes
import SoftmaxCore

/// Native executor that drains one `BrowserSurfaceMailbox` incarnation into
/// `BrowserBridgeAdapter`. Lives in the app target (not SoftmaxBrowser) so protocol
/// tests can keep compiling the adapter without SoftmaxCore.
///
/// The mailbox never executes anything and never consents. Every effect still goes
/// through `BrowserBridgeAdapter.handle`, and `browser.commit` still cannot proceed
/// unless `command.isCurrent` is true after the person returns from the card.
final class BrowserSurfaceOwner: @unchecked Sendable {
    private let lock = NSLock()
    private var mailbox: BrowserSurfaceMailbox?
    private var adapter: BrowserBridgeAdapter?
    private var pump: Task<Void, Never>?

    func attach(mailbox: BrowserSurfaceMailbox, adapter: BrowserBridgeAdapter) {
        lock.lock()
        let previous = pump
        self.mailbox = mailbox
        self.adapter = adapter
        lock.unlock()
        previous?.cancel()
        mailbox.setHandlers(.init(
            wake: { [weak self] in Task { await self?.drain() } },
            fence: { [adapter] fence in
                Task {
                    switch fence {
                    case .stopAll:
                        await adapter.kill(reason: "runtime_kill")
                    case .endTask(let owner):
                        await adapter.endTask(cogletID: owner)
                    }
                }
            }))
        Task { [adapter, mailbox] in await adapter.setEventHandler { [weak mailbox] operation, payload in
            guard let mailbox, let bytes = try? CogletTypes.CBORCodec.encodeProfile(payload) else { return }
            mailbox.observe(operation: operation, payload: bytes)
        } }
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
        lock.lock()
        let mailbox = self.mailbox
        let adapter = self.adapter
        let pump = self.pump
        self.mailbox = nil
        self.adapter = nil
        self.pump = nil
        lock.unlock()
        pump?.cancel()
        mailbox?.setHandlers(nil)
        if let adapter { Task { await adapter.setEventHandler(nil) } }
    }

    private func drain() async {
        let (mailbox, adapter) = lock.withLock { (self.mailbox, self.adapter) }
        guard let mailbox, let adapter, let next = mailbox.nextRunnable() else { return }
        let command = next.command
        let startsTask = next.startsTask
        let task = Task {
            let result = await Self.execute(command, startsTask: startsTask, adapter: adapter)
            mailbox.finish(command, result)
            await Self.publishTabs(adapter: adapter, mailbox: mailbox, owner: command.owner)
        }
        mailbox.attach(task: task, to: command)
    }

    private static func execute(_ command: BrowserSurfaceCommand, startsTask: Bool,
                                adapter: BrowserBridgeAdapter) async -> BrowserSurfaceResult {
        guard command.isCurrent else { return .cancelled }
        do {
            if startsTask { try await adapter.beginTask(cogletID: command.owner, label: command.taskLabel) }
            guard command.isCurrent else { return .cancelled }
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
