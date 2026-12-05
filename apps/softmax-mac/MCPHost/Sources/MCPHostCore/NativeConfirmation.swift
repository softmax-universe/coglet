#if os(macOS)
import Foundation
import AppKit

public final class MCPNativeConfirmation: @unchecked Sendable {
    public init() {}
    @MainActor var visiblePromptCount: Int { prompts.values.filter { $0.isVisible }.count }
    private let lock = NSLock()
    private var stopped = false
    private var pending: [UUID: Response] = [:]
    @MainActor private var prompts: [UUID: Prompt] = [:]

    /// Revoke synchronously, including the blocked worker. Window dismissal is
    /// main-queue work, but a queued Approve can no longer change the decision.
    /// Unlike stop(), this permits a fresh request after an adapter epoch change.
    public func cancelPending() { cancel(permanently: false) }
    public func stop() { cancel(permanently: true) }
    private func cancel(permanently: Bool) {
        lock.lock()
        if permanently { stopped = true }
        let revoked = pending
        pending.removeAll()
        for response in revoked.values { response.finish(false) }
        lock.unlock()
        DispatchQueue.main.async { [self] in
            // Do not dismiss a new epoch's prompt if it raced this callback.
            for id in revoked.keys { dismiss(id) }
        }
    }
    public func request(_ consent: MCPConsent, timeout: TimeInterval, token: MCPCancellationToken) throws -> Bool {
        // Only an adapter worker may wait; the protocol/AppKit thread must run.
        guard !Thread.isMainThread, timeout.isFinite, timeout > 0 else { return false }
        let id = UUID(), response = Response()
        let registration = try token.register { [self] in
            response.finish(false)
            DispatchQueue.main.async { [self] in dismiss(id) }
        }
        defer { registration.release() }
        lock.lock()
        guard !stopped else { lock.unlock(); return false }
        pending[id] = response
        lock.unlock()
        DispatchQueue.main.async { [self] in
            guard !response.finished else { return }
            let prompt = Prompt(consent: consent, response: response)
            prompts[id] = prompt
            prompt.show()
        }
        defer {
            lock.lock(); pending.removeValue(forKey: id); lock.unlock()
            DispatchQueue.main.async { [self] in dismiss(id) }
        }
        return response.wait(timeout)
    }
    @MainActor private func dismiss(_ id: UUID) {
        guard let prompt = prompts.removeValue(forKey: id) else { return }
        prompt.close()
    }
    /// Shutdown cannot rely on another main-queue turn after the loop exits.
    @MainActor public func closeWindows() {
        let open = prompts
        prompts.removeAll()
        for prompt in open.values { prompt.close() }
    }
    private final class Response: @unchecked Sendable {
        private let semaphore = DispatchSemaphore(value: 0)
        private let lock = NSLock()
        private var decision: Bool?
        var finished: Bool { lock.lock(); defer { lock.unlock() }; return decision != nil }
        func finish(_ value: Bool) {
            lock.lock()
            guard decision == nil else { lock.unlock(); return }
            decision = value
            lock.unlock()
            semaphore.signal()
        }
        func wait(_ timeout: TimeInterval) -> Bool {
            if semaphore.wait(timeout: .now() + timeout) == .timedOut {
                finish(false)
                return false
            }
            lock.lock(); defer { lock.unlock() }; return decision == true
        }
    }
    @MainActor private final class Prompt: NSObject, NSWindowDelegate {
        private let alert = NSAlert()
        private let response: Response
        init(consent: MCPConsent, response: Response) {
            self.response = response
            super.init()
            alert.messageText = "Approve MCP write?"
            alert.informativeText = "Server: \(consent.server)\nAccount: \(consent.account ?? "none")\nTool: \(consent.tool)\n\n\(consent.summary)\n\n\(consent.argumentPreview)"
            alert.addButton(withTitle: "Approve")
            alert.addButton(withTitle: "Decline")
            alert.layout()
            alert.window.delegate = self
            alert.window.isReleasedWhenClosed = false
            alert.buttons[0].target = self; alert.buttons[0].action = #selector(approve)
            alert.buttons[1].target = self; alert.buttons[1].action = #selector(decline)
            // Fail closed on Return; approval requires an explicit selection.
            alert.buttons[0].keyEquivalent = ""
            alert.buttons[1].keyEquivalent = "\r"
        }
        var isVisible: Bool { alert.window.isVisible }
        func show() {
            guard !response.finished else { return }
            NSApp.activate(ignoringOtherApps: true)
            // Deliberately no runModal/beginModalSession: socket controls and
            // tick must keep running while this standalone window is visible.
            alert.window.center()
            alert.window.makeKeyAndOrderFront(nil)
        }
        func close() { response.finish(false); alert.window.close() }
        @objc private func approve() { response.finish(true); close() }
        @objc private func decline() { close() }
        func windowWillClose(_ notification: Notification) { response.finish(false) }
    }
}

#endif
