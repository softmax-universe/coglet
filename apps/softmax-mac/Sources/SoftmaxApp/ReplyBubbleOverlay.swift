import AppKit
import SwiftUI
import SoftmaxCore

@MainActor
private final class ReplyBubblePanel: NSPanel {
    override var canBecomeKey: Bool { false }
    override var canBecomeMain: Bool { false }
}

/// Takes a right or Control click anywhere on the bubble, so that it opens this view's `menu`.
@MainActor
private final class ReplyBubbleContentView: NSView {
    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }

    override func hitTest(_ point: NSPoint) -> NSView? {
        let hit = super.hitTest(point)
        guard hit != nil, let event = NSApp.currentEvent,
              event.type == .rightMouseDown
                || (event.type == .leftMouseDown && event.modifierFlags.contains(.control))
        else { return hit }
        return self
    }
}

/// The bubble's own menu. It knows whether it is open, because the reply must not expire then.
@MainActor
private final class ReplyBubbleMenu: NSMenu, NSMenuDelegate {
    private(set) var isOpen = false
    private let copyReply: () -> Void

    init(copy: @escaping () -> Void) {
        copyReply = copy
        super.init(title: "")
        allowsContextMenuPlugIns = false
        delegate = self
        let item = NSMenuItem(title: "Copy", action: #selector(chooseCopy), keyEquivalent: "")
        item.target = self
        addItem(item)
    }

    @available(*, unavailable)
    required init(coder: NSCoder) { fatalError("init(coder:) is not used") }

    func menuWillOpen(_ menu: NSMenu) { isOpen = true }
    func menuDidClose(_ menu: NSMenu) { isOpen = false }
    @objc private func chooseCopy() { copyReply() }
}

@MainActor
final class ReplyBubbleState: ObservableObject {
    @Published var text = ""
}

/// Babybear's latest reply as text, floating above the head and anything already stacked there.
/// It never takes focus, and is excluded from `SoftmaxApp.appWindows` and screen capture.
@MainActor
final class ReplyBubbleOverlay {
    private let presenter: ReplyPresenter
    private let isSpeaking: () -> Bool
    private let onDismiss: (() -> Void)?
    private let pasteboard: NSPasteboard
    private let state = ReplyBubbleState()
    private var panel: NSPanel?
    private var menu: ReplyBubbleMenu?
    private var size = CGSize(width: ReplyBubbleView.width, height: 52)
    private var anchor: CGRect?
    private var hovered = false
    private var timer: Timer?

    init(presenter: ReplyPresenter, isSpeaking: @escaping () -> Bool,
         onDismiss: (() -> Void)? = nil, pasteboard: NSPasteboard = .general) {
        self.presenter = presenter
        self.isSpeaking = isSpeaking
        self.onDismiss = onDismiss
        self.pasteboard = pasteboard
        presenter.held = { [weak self] in
            self?.hovered == true || self?.menu?.isOpen == true || self?.isSpeaking() == true
        }
    }

    var visibleFrame: CGRect? { panel?.isVisible == true ? panel?.frame : nil }

    /// `anchor` covers the head and everything floating above it; nil hides the bubble.
    func sync(anchor: CGRect?) {
        self.anchor = anchor
        presenter.tick()
        guard let text = presenter.visibleText, anchor != nil else { hide(); return }
        if state.text != text { state.text = text }
        let target = ensurePanel()
        switch UserDefaults.standard.string(forKey: "appearance") {
        case "Dark": target.appearance = NSAppearance(named: .darkAqua)
        case "Light": target.appearance = NSAppearance(named: .aqua)
        default: target.appearance = nil
        }
        position()
        if !target.isVisible { target.orderFrontRegardless() }
        guard timer == nil else { return }
        let timer = Timer(timeInterval: 0.5, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated { () -> Void in self?.presenter.tick() }
        }
        RunLoop.main.add(timer, forMode: .common)
        self.timer = timer
    }

    func shutdown() {
        hide()
        if let panel { SoftmaxWindowExclusionRegistry.shared.unregister(panel) }
        panel = nil
    }

    private func hide() {
        timer?.invalidate(); timer = nil
        hovered = false
        menu?.cancelTracking()
        panel?.orderOut(nil)
    }

    /// The whole reply on screen, including what has to be scrolled to.
    private func copyReply() {
        guard visibleFrame != nil else { return }
        pasteboard.clearContents()
        pasteboard.setString(state.text, forType: .string)
    }

    private func position() {
        guard let panel, let anchor else { return }
        let center = CGPoint(x: anchor.midX, y: anchor.midY)
        guard let screen = NSScreen.screens.first(where: { $0.frame.contains(center) }) ?? NSScreen.main else { return }
        let frame = OrbGeometry.overheadFrame(anchor: anchor, size: size, in: screen.visibleFrame)
        if panel.frame != frame { panel.setFrame(frame, display: true) }
    }

    /// Dismisses the bubble and notifies the owner so any active speech playback stops too.
    func dismiss() {
        presenter.dismiss()
        onDismiss?()
    }

    private func ensurePanel() -> NSPanel {
        if let panel { return panel }
        let created = ReplyBubblePanel(contentRect: CGRect(origin: .zero, size: size),
                                       styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
        created.title = "Softmax Reply"
        created.identifier = NSUserInterfaceItemIdentifier("softmax.reply_bubble")
        created.level = .floating
        created.isOpaque = false
        created.backgroundColor = .clear
        created.hasShadow = false
        created.hidesOnDeactivate = false
        created.isReleasedWhenClosed = false
        created.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
        let state = state
        let hosting = FirstMouseHostingView(rootView: SoftmaxWindowRoot(paintsBackground: false) {
            ReplyBubbleView(state: state, copy: { [weak self] in self?.copyReply() },
                            dismiss: { [weak self] in self?.dismiss() },
                            hover: { [weak self] in self?.hovered = $0 },
                            resize: { [weak self] size in
                                self?.size = size
                                self?.position()
                            })
        })
        // Only the overlay sizes the panel, as in `OrbOverlay`.
        hosting.sizingOptions = []
        let content = ReplyBubbleContentView(frame: created.contentLayoutRect)
        let menu = ReplyBubbleMenu(copy: { [weak self] in self?.copyReply() })
        content.menu = menu
        self.menu = menu
        hosting.frame = content.bounds
        hosting.autoresizingMask = [.width, .height]
        content.addSubview(hosting)
        created.contentView = content
        SoftmaxWindowExclusionRegistry.shared.register(created)
        panel = created
        return created
    }
}

struct ReplyBubbleView: View {
    static let width: CGFloat = 300
    private static let maxTextHeight: CGFloat = 260
    @ObservedObject var state: ReplyBubbleState
    let copy: () -> Void
    let dismiss: () -> Void
    let hover: (Bool) -> Void
    let resize: (CGSize) -> Void
    @State private var textHeight: CGFloat = 20
    @Environment(\.softmaxTextScale) private var scale

    var body: some View {
        HStack(alignment: .top, spacing: 8) {
            ScrollView(.vertical) {
                Text(state.text)
                    .font(.system(size: 13 * scale))
                    .fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { textHeight = $0 }
                    .accessibilityAction(named: "Copy", copy)
            }
            .frame(height: min(textHeight, Self.maxTextHeight))
            .scrollDisabled(textHeight <= Self.maxTextHeight)
            Button(action: dismiss) {
                Image(systemName: "xmark").font(.system(size: 10 * scale, weight: .bold)).foregroundStyle(.secondary)
                    .frame(width: 18, height: 18).contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Dismiss reply")
            .accessibilityIdentifier("reply_bubble.dismiss")
        }
        .padding(14)
        .frame(width: scale > 1 ? Self.width + 60 : Self.width)
        .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 18, style: .continuous))
        .fixedSize()
        .onHover(perform: hover)
        .onGeometryChange(for: CGSize.self) { $0.size } action: { size in
            // Apply the measured content size after SwiftUI finishes this layout pass.
            DispatchQueue.main.async { resize(size) }
        }
    }
}
