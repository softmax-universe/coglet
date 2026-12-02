import Foundation
import AppKit
#if canImport(SoftmaxBrowserKit)
import SoftmaxBrowserKit
#endif
#if canImport(SoftmaxScreen)
import SoftmaxScreen
#endif

/// Unconditional native confirmation for every `browser.commit`. "Cancel" is the default
/// button (Return declines); approval requires an explicit click on "Allow once". The card
/// is registered with the capture-exclusion registry so it never appears in screenshots.
public final class NativeBrowserConsentPresenter: BrowserConsentPresenting, @unchecked Sendable {
    public static let timeoutSeconds: Double = 120
    private let lock = NSLock()
    private var active: Int = 0
    private var cancelledEpoch: UInt64 = 0

    public init() {}

    public func requestConsent(_ request: BrowserConsentRequest) async -> Bool {
        let epoch = lock.withLock { cancelledEpoch }
        return await MainActor.run { () -> Bool in
            let alert = NSAlert()
            alert.alertStyle = .critical
            alert.messageText = "Allow Softmax to \(request.action) on \(request.origin)?"
            let label = request.taskLabel.map { "Task: \($0)\n" } ?? ""
            alert.informativeText = "\(label)Control: \(request.target)\nSite: \(request.origin)\n\nThe coglet described this as:\n“\(request.summary)”\n\nThis happens only if you allow it now."
            alert.addButton(withTitle: "Cancel")        // default (Return)
            alert.addButton(withTitle: "Allow once")
            alert.buttons[0].keyEquivalent = "\r"
            alert.buttons[1].keyEquivalent = ""
            SoftmaxWindowExclusionRegistry.shared.register(alert.window)
            defer { SoftmaxWindowExclusionRegistry.shared.unregister(alert.window) }
            let stale = self.lock.withLock { () -> Bool in self.active += 1; return epoch != self.cancelledEpoch }
            defer { self.lock.withLock { self.active -= 1 } }
            if stale { return false }
            NSApp.activate(ignoringOtherApps: true)
            let timer = Timer.scheduledTimer(withTimeInterval: Self.timeoutSeconds, repeats: false) { _ in
                NSApp.abortModal()
            }
            defer { timer.invalidate() }
            let response = alert.runModal()
            let cancelled = self.lock.withLock { epoch != self.cancelledEpoch }
            return !cancelled && response == .alertSecondButtonReturn
        }
    }

    public func cancelAll() async {
        let any = lock.withLock { () -> Bool in cancelledEpoch &+= 1; return active > 0 }
        if any { await MainActor.run { NSApp.abortModal() } }
    }
}
