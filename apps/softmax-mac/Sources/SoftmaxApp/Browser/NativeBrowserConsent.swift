import Foundation
import AppKit
#if canImport(SoftmaxBrowserKit)
import SoftmaxBrowserKit
#endif
#if canImport(SoftmaxScreen)
import SoftmaxScreen
#endif

/// Single-assignment response. Revocation resolves before any main-actor hop;
/// neither a queued Allow click nor late continuation registration can undo it.
final class BrowserConsentDecision: @unchecked Sendable {
    private let lock = NSLock()
    private var answer: Bool?
    private var continuation: CheckedContinuation<Bool, Never>?

    var isPending: Bool { lock.withLock { answer == nil } }

    func install(_ continuation: CheckedContinuation<Bool, Never>) {
        let result = lock.withLock { () -> Bool? in
            if let answer { return answer }
            self.continuation = continuation
            return nil
        }
        if let result { continuation.resume(returning: result) }
    }

    func resolve(_ value: Bool) {
        let waiting = lock.withLock { () -> CheckedContinuation<Bool, Never>? in
            guard answer == nil else { return nil }
            answer = value
            let waiting = continuation
            continuation = nil
            return waiting
        }
        waiting?.resume(returning: value)
    }
}

/// Native confirmation for every browser.commit, and once per task for reading the
/// person's browser data. This is a modeless NSAlert
/// window: the main actor never enters runModal, so Kill/termination can resolve
/// consent and dismiss this exact request without stopping unrelated UI.
public final class NativeBrowserConsentPresenter: BrowserConsentPresenting, @unchecked Sendable {
    public static let timeoutSeconds: Double = 120
    private let lock = NSLock()
    private var decisions: [UUID: BrowserConsentDecision] = [:]
    @MainActor private var windows: [UUID: BrowserConsentWindow] = [:]

    public init() {}

    public func requestConsent(_ request: BrowserConsentRequest) async -> Bool {
        let id = UUID(), decision = BrowserConsentDecision()
        lock.withLock { decisions[id] = decision }
        let result = await withTaskCancellationHandler {
            await withCheckedContinuation { continuation in
                decision.install(continuation)
                if Task.isCancelled { decision.resolve(false) }
                Task { @MainActor in self.present(id: id, decision: decision, request: request) }
            }
        } onCancel: {
            decision.resolve(false)
            Task { @MainActor in self.dismiss(id: id) }
        }
        await dismiss(id: id)
        return result
    }

    public func cancelAll() async {
        let active = lock.withLock { decisions }
        for decision in active.values { decision.resolve(false) }
        // Exact IDs only: a delayed cancellation must never close a successor.
        await MainActor.run { for id in active.keys { self.dismiss(id: id) } }
    }

    @MainActor private func present(id: UUID, decision: BrowserConsentDecision, request: BrowserConsentRequest) {
        guard decision.isPending else { dismiss(id: id); return }
        let window = BrowserConsentWindow(request: request) { [weak self] approved in
            decision.resolve(approved)
            self?.dismiss(id: id)
        }
        windows[id] = window
        window.show()
        // Cancellation can win while AppKit builds the window. Never leave that
        // stale card visible or treat a late button action as a new approval.
        if !decision.isPending { dismiss(id: id) }
    }

    @MainActor private func dismiss(id: UUID) {
        lock.withLock { _ = decisions.removeValue(forKey: id) }
        windows.removeValue(forKey: id)?.dismiss()
    }
}

@MainActor
private final class BrowserConsentWindow: NSObject, NSWindowDelegate {
    private let alert = NSAlert()
    private let respond: @MainActor (Bool) -> Void
    private var timeout: Task<Void, Never>?

    init(request: BrowserConsentRequest, respond: @escaping @MainActor (Bool) -> Void) {
        self.respond = respond
        super.init()
        alert.alertStyle = .critical
        alert.messageText = "Allow Softmax to \(request.action) on \(request.origin)\(request.coversTask ? " until this task ends" : "")?"
        if request.script != nil { alert.messageText = "Allow Softmax to run this script on \(request.origin)?" }
        let label = request.taskLabel.map { "Task: \($0)\n" } ?? ""
        alert.informativeText = request.coversTask
            ? "\(label)Sites: \(request.target)\n\nThe coglet can \(request.summary) on these sites as often as it wants, without asking again. A page could mislead it into looking at more than the task needs.\n\nPress Stop to end this early."
            : "\(label)Control: \(request.target)\nSite: \(request.origin)\n\nThe coglet described this as:\n“\(request.summary)”\n\nThis happens only if you allow it now."
        if let script = request.script {
            alert.informativeText = "\(label)The coglet described this as:\n“\(request.summary)”\n\nBelow is the whole \(request.target). It can read and change this page. Allow it only if you asked for something like this."
            alert.accessoryView = Self.codeView(script)
        }
        alert.addButton(withTitle: "Cancel")
        alert.addButton(withTitle: request.coversTask ? "Allow for this task" : "Allow once")
        alert.buttons[0].keyEquivalent = "\r" // Return declines; no approval shortcut.
        alert.buttons[1].keyEquivalent = ""
        alert.buttons[0].target = self
        alert.buttons[0].action = #selector(decline)
        alert.buttons[1].target = self
        alert.buttons[1].action = #selector(approve)
        alert.layout()
        // Consent must remain reachable while the person uses another app,
        // including a full-screen browser in a different Space.
        alert.window.level = .floating
        alert.window.canHide = false // also while Softmax is hidden
        alert.window.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
        alert.window.delegate = self
        alert.window.isReleasedWhenClosed = false
        alert.window.styleMask.insert(.closable)
        alert.window.identifier = NSUserInterfaceItemIdentifier("softmax.browser.consent")
    }

    /// The code as plain text that wraps, so that nothing is out of sight at the side.
    static func codeView(_ script: String) -> NSScrollView {
        let scroll = NSTextView.scrollableTextView()
        scroll.frame = NSRect(x: 0, y: 0, width: 560, height: 260)
        scroll.borderType = .bezelBorder
        scroll.autohidesScrollers = false
        scroll.scrollerStyle = .legacy
        if let view = scroll.documentView as? NSTextView {
            view.isEditable = false
            view.isSelectable = true
            view.isRichText = false
            view.font = .monospacedSystemFont(ofSize: 11, weight: .regular)
            view.textColor = .textColor
            view.backgroundColor = .textBackgroundColor
            view.string = script
            view.setAccessibilityLabel("Script")
            view.setAccessibilityIdentifier("softmax.browser.consent.script")
        }
        return scroll
    }

    func show() {
        SoftmaxWindowExclusionRegistry.shared.register(alert.window)
        NSApp.activate(ignoringOtherApps: true)
        alert.window.center()
        alert.window.makeKeyAndOrderFront(nil)
        timeout = Task { [weak self] in
            do { try await Task.sleep(for: .seconds(NativeBrowserConsentPresenter.timeoutSeconds)) }
            catch { return }
            self?.respond(false)
        }
    }

    func dismiss() {
        timeout?.cancel(); timeout = nil
        SoftmaxWindowExclusionRegistry.shared.unregister(alert.window)
        alert.window.delegate = nil
        alert.window.orderOut(nil)
        alert.window.close()
    }

    @objc private func decline() { respond(false) }
    @objc private func approve() { respond(true) }
    func windowWillClose(_ notification: Notification) { respond(false) }
}
