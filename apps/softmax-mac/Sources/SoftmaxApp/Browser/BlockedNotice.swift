import AppKit
#if canImport(SoftmaxScreen)
import SoftmaxScreen
#endif

/// Why a request could not be done, when only the person can change that.
public struct BlockedNotice: Sendable, Equatable {
    public let id: String
    public let title: String
    public let text: String
    /// A button that takes the person to where they can change it. Without it the card only tells.
    public let action: String?

    /// Manual fallback until the connected extension explicitly advertises native enable.
    public static let extensionEnable = BlockedNotice(
        id: "extension_off", title: "Softmax is turned off in Chrome",
        text: "Turn Softmax on and ask for this task again as a new request. Nothing already sent will be replayed. You will still be asked for browser approvals.",
        action: "Turn on and continue")
    public static let extensionEnableFailed = BlockedNotice(
        id: "extension_enable_failed", title: "Chrome access was not confirmed",
        text: "Nothing was continued. Check the Softmax icon in Chrome’s toolbar and turn it on if needed, or update the extension. Then ask again.",
        action: nil)

    public static let extensionOff = BlockedNotice(
        id: "extension_off", title: "Softmax is turned off in Chrome",
        text: "Click the Softmax icon in Chrome’s toolbar, which shows OFF, to turn it on. Update the extension if native enable is unavailable. Then ask again.",
        action: nil)
    public static let noAccessibility = BlockedNotice(
        id: "no_accessibility", title: "Softmax needs Accessibility access to move windows",
        text: "Allow Softmax under Privacy & Security, Accessibility, in System Settings. After macOS confirms access, your original words will be sent as a new request. Nothing already sent will be replayed.",
        action: "Open Accessibility Settings")
}

/// Shows a `BlockedNotice` as a modeless card that stays above other apps, also full-screen ones.
/// It grants nothing and nothing waits for it. `act` runs only when the card's button is pressed;
/// closing the card, "Not now" and the timeout do nothing. Once per notice and turn.
@MainActor
public final class BlockedNoticePresenter {
    public static let timeoutSeconds: Double = 120
    private var lastTurn: [String: String] = [:]
    private var cards: [String: BlockedNoticeWindow] = [:]

    private let timeout: Duration
    public init(timeout: Duration = .seconds(120)) { self.timeout = timeout }

    public func show(_ notice: BlockedNotice, turn: String?, act: @escaping @MainActor () -> Void = {}) {
        if let turn {
            guard lastTurn[notice.id] != turn else { return }
            lastTurn[notice.id] = turn
        }
        guard cards[notice.id] == nil else { return }
        let card = BlockedNoticeWindow(notice, timeout: timeout) { [weak self] pressed in
            guard let card = self?.cards.removeValue(forKey: notice.id) else { return }
            card.dismiss()
            if pressed, notice.action != nil { act() }
        }
        cards[notice.id] = card
        card.show()
    }

    public func dismissAll() {
        for card in cards.values { card.dismiss() }
        cards = [:]
    }
}

@MainActor
private final class BlockedNoticeWindow: NSObject, NSWindowDelegate {
    private let alert = NSAlert()
    private let respond: @MainActor (Bool) -> Void
    private var timeout: Task<Void, Never>?
    private let duration: Duration

    init(_ notice: BlockedNotice, timeout: Duration, respond: @escaping @MainActor (Bool) -> Void) {
        self.respond = respond
        self.duration = timeout
        super.init()
        alert.messageText = notice.title
        alert.informativeText = notice.text
        let close = alert.addButton(withTitle: notice.action == nil ? "OK" : "Not now")
        close.keyEquivalent = "\r" // Return only closes.
        close.target = self
        close.action = #selector(decline)
        if let action = notice.action {
            let button = alert.addButton(withTitle: action)
            button.keyEquivalent = ""
            button.target = self
            button.action = #selector(press)
        }
        alert.layout()
        alert.window.level = .floating
        alert.window.canHide = false
        alert.window.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
        alert.window.delegate = self
        alert.window.isReleasedWhenClosed = false
        alert.window.styleMask.insert(.closable)
        alert.window.identifier = NSUserInterfaceItemIdentifier("softmax.blocked.\(notice.id)")
    }

    func show() {
        SoftmaxWindowExclusionRegistry.shared.register(alert.window)
        NSApp.activate(ignoringOtherApps: true)
        alert.window.center()
        alert.window.makeKeyAndOrderFront(nil)
        let duration = duration
        timeout = Task { [weak self] in
            do { try await Task.sleep(for: duration) }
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
    @objc private func press() { respond(true) }
    func windowWillClose(_ notification: Notification) { respond(false) }
}
