import AppKit
import SwiftUI
import SoftmaxCore
import SoftmaxAppSurface
import FaceMac

/// Owns both panels. Hiding the optional orb also hides its attached conversation.
@MainActor
final class OrbOverlay: NSObject, NSWindowDelegate {
    private let model: ShellModel
    var conversationAnchor: (() -> CGRect?)?
    var overheadObstructionFrame: (() -> CGRect?)?
    var onGeometryChange: (() -> Void)?
    var onChatFrameChange: (() -> Void)?
    var chatFrame: CGRect? { chat?.isVisible == true ? chat?.frame : nil }
    var orbFrame: CGRect? { orb?.isVisible == true ? orb?.frame : nil }
    private var orb: NSPanel?
    private var chat: NSPanel?
    private var chatSize = CGSize(width: 320, height: 96)
    let bubble = BubbleState()
    private var screenObserver: NSObjectProtocol?
    var onChange: (() -> Void)?
    private var orbControl: NativeButtonRegistration?
    private var orbVoiceControl: OrbVoiceRegistration?
    private lazy var chatControls = NativeWindowControlRegistration(registry: model.appControls)

    private func retireControls() {
        do {
            try orbControl?.invalidate()
            orbControl = nil
            try orbVoiceControl?.invalidate()
            orbVoiceControl = nil
            try chatControls.invalidate()
        } catch { model.appControlFailure(.exhausted) }
    }

    init(model: ShellModel) {
        self.model = model
        super.init()
        screenObserver = NotificationCenter.default.addObserver(
            forName: NSApplication.didChangeScreenParametersNotification, object: nil, queue: .main
        ) { [weak self] _ in
            Task { @MainActor in self?.snap() }
        }
    }

    func setVisible(_ visible: Bool) {
        guard visible else {
            // Retire the presentation before native hide; queued requests must
            // not acquire the same NSPanel's next presentation.
            retireControls()
            orb?.orderOut(nil)
            model.faceHost.setOrbVisible(false)
            chat?.orderOut(nil)
            model.faceHost.setConversationVisible(false)
            model.cancelHubConversation(); model.ptt.cancel()
            onGeometryChange?()
            onChange?()
            return
        }
        if orb == nil {
            let panel = NSPanel(contentRect: CGRect(x: 0, y: 0, width: 68, height: 68),
                                styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
            panel.title = "Softmax Orb"
            panel.delegate = self
            panel.identifier = NSUserInterfaceItemIdentifier("softmax.orb")
            panel.level = .floating
            panel.hidesOnDeactivate = false
            panel.isReleasedWhenClosed = false
            panel.isOpaque = false
            panel.backgroundColor = .clear
            panel.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
            let button = OrbButton(frame: CGRect(x: 0, y: 0, width: 68, height: 68))
            button.title = ""
            button.bezelStyle = .circular
            button.image = NSImage(systemSymbolName: "waveform.circle.fill", accessibilityDescription: "Open Softmax chat")
            button.imageScaling = .scaleProportionallyUpOrDown
            button.setAccessibilityLabel("Open Softmax chat")
            button.setAccessibilityHelp("Click for chat. Right-click for voice. Drag to a screen edge.")
            button.onClick = { [weak self] in self?.toggleChat() }
            button.onVoice = { [weak self] in self?.showChat(voice: true) }
            button.onDrop = { [weak self] in self?.snap() }
            let canvas = BabybearCanvas(rootView: BabybearPresence(host: model.faceHost, visible: true))
            // The native button owns geometry; artwork must not resize its window
            // from windowDidLayout (a constraint-update cycle on macOS 26).
            canvas.sizingOptions = []
            canvas.frame = button.bounds
            canvas.autoresizingMask = [.width, .height]
            button.isBordered = false
            button.image = nil
            button.addSubview(canvas)
            panel.contentView = button
            if let screen = NSScreen.main {
                panel.setFrameOrigin(CGPoint(x: screen.visibleFrame.maxX - 168, y: screen.visibleFrame.minY + 100))
            }
            SoftmaxWindowExclusionRegistry.shared.register(panel)
            orb = panel
        }
        snap()
        model.faceHost.setOrbVisible(true)
        orb?.orderFrontRegardless()
        onGeometryChange?()
        positionChat()
        if orbControl?.isActive != true, let button = orb?.contentView as? NSButton {
            do {
                orbControl = try NativeButtonRegistration(button: button, registry: model.appControls,
                    id: "orb.open_chat", window: "orb", route: "orb")
            } catch { model.appControlFailure(.invalidRegistration) }
        }
        if orbVoiceControl?.isActive != true, let button = orb?.contentView as? OrbButton {
            do { orbVoiceControl = try OrbVoiceRegistration(button: button, registry: model.appControls) }
            catch { model.appControlFailure(.invalidRegistration) }
        }
        onChange?()
    }

    private func snap() {
        guard let orb, let screen = screen(for: orb) else { return }
        orb.setFrameOrigin(OrbGeometry.snapped(orb.frame.origin, in: screen.visibleFrame))
        onGeometryChange?()
        positionChat()
    }

    private func screen(for panel: NSPanel) -> NSScreen? {
        let center = CGPoint(x: panel.frame.midX, y: panel.frame.midY)
        return NSScreen.screens.first { $0.frame.contains(center) } ?? NSScreen.main
    }

    func positionChat() {
        guard let chat, var anchor = conversationAnchor?() ?? orb?.frame else { return }
        let center = CGPoint(x: anchor.midX, y: anchor.midY)
        guard let screen = NSScreen.screens.first(where: { $0.frame.contains(center) }) ?? NSScreen.main else { return }
        if let obstruction = overheadObstructionFrame?() {
            anchor = anchor.union(obstruction)
        }
        let frame = OrbGeometry.overheadFrame(anchor: anchor, size: chatSize, in: screen.visibleFrame)
        guard chat.frame != frame else { return }
        chat.setFrame(frame, display: false)
        onChatFrameChange?()
    }

    @discardableResult func dismissVisibleBubble() -> Bool {
        guard chat?.isVisible == true else { return false }
        dismissChat()
        return true
    }

    func hideChat() {
        do { try chatControls.invalidate() }
        catch { model.appControlFailure(.exhausted) }
        chat?.orderOut(nil)
        model.faceHost.setConversationVisible(false)
        onChange?()
    }

    private func toggleChat() {
        if chat?.isVisible == true {
            do { try chatControls.invalidate() }
            catch { model.appControlFailure(.exhausted) }
            chat?.orderOut(nil)
            model.faceHost.setConversationVisible(false)
            endConversation()
            onChange?()
        } else { showChat(voice: false) }
    }

    /// Clicking Babybear opens the halo, and clicking again closes it.
    func toggleHalo() {
        if chat?.isVisible == true, bubble.presentation == .halo { dismissChat() } else { showChat(voice: false) }
    }

    /// The halo holds the reply toggles, so closing it must not cut off the reply being adjusted.
    private func endConversation() {
        let adjusting = bubble.presentation == .halo && model.ptt.state != .listening
        bubble.presentation = nil
        guard !adjusting else { return }
        model.cancelHubConversation(); model.ptt.cancel()
    }

    func orderConversationBehind(_ settings: NSWindow) {
        guard let chat, chat.isVisible else { return }
        chat.level = settings.level
        chat.order(.below, relativeTo: settings.windowNumber)
    }

    func showChat(voice: Bool, typing: Bool = false, activate: Bool = true) {
        // `voice == true` opens the inline composer (Type); otherwise the Talk/Type halo.
        model.refreshPermissions()
        if chat == nil {
            let panel = BabybearBubblePanel(contentRect: CGRect(origin: .zero, size: chatSize),
                                            styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
            panel.title = "Softmax Chat"
            panel.delegate = self
            panel.identifier = NSUserInterfaceItemIdentifier("softmax.chat")
            panel.hidesOnDeactivate = false
            panel.isReleasedWhenClosed = false
            panel.isOpaque = false
            panel.backgroundColor = .clear
            panel.hasShadow = false
            panel.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
            let hosting = BubbleHostingView(rootView: SoftmaxWindowRoot(paintsBackground: false) {
                BubbleView(model: model, state: bubble, dismiss: { [weak self] in self?.dismissChat() },
                           resize: { [weak self] size in
                               self?.chatSize = size
                               self?.positionChat()
                           })
            })
            // Only the overlay sizes the panel. A root NSHostingView can resize its
            // window during layout, even when the host has no sizing options.
            hosting.sizingOptions = []
            let content = NSView(frame: panel.contentLayoutRect)
            hosting.frame = content.bounds
            hosting.autoresizingMask = [.width, .height]
            content.addSubview(hosting)
            panel.contentView = content
            SoftmaxWindowExclusionRegistry.shared.register(panel)
            chat = panel
        }
        syncPanelAppearance()
        bubble.presentation = typing ? .composer : .halo
        positionChat()
        chat?.level = .floating
        if activate { NSApp.activate(ignoringOtherApps: true) }
        model.faceHost.updateFromShell()
        model.faceHost.setConversationVisible(true)
        if activate { chat?.makeKeyAndOrderFront(nil) }
        else { chat?.orderFrontRegardless() }
        synchronizeControls()

        onChange?()
    }

    func dismissChat() {
        chat?.close()
    }

    private func syncPanelAppearance() {
        switch UserDefaults.standard.string(forKey: "appearance") {
        case "Dark": chat?.appearance = NSAppearance(named: .darkAqua)
        case "Light": chat?.appearance = NSAppearance(named: .aqua)
        default: chat?.appearance = nil
        }
    }

    func windowDidMove(_ notification: Notification) {
        guard (notification.object as? NSWindow) === orb else { return }
        onGeometryChange?()
        positionChat()
    }

    func windowDidResize(_ notification: Notification) {
        guard (notification.object as? NSWindow) === chat else { return }
    }

    func windowWillClose(_ notification: Notification) {
        guard (notification.object as? NSWindow) === chat else { return }
        model.faceHost.setConversationVisible(false)
        endConversation()
        do { try chatControls.invalidate() }
        catch { model.appControlFailure(.exhausted) }
        Task { @MainActor [weak self] in self?.onChange?() }
    }

    func synchronizeControls() {
        do {
            try chatControls.synchronize(window: chat, id: "chat",
                route: bubble.presentation == .halo ? "voice" : "chat")
        } catch { model.appControlFailure(.invalidRegistration) }
    }
}

enum BubblePresentation: Equatable { case halo, composer }

@MainActor
final class BubbleState: ObservableObject {
    @Published var presentation: BubblePresentation?
    /// The typed, unsent message. It outlives the composer view and is never written to disk.
    @Published var draft = ""
}

/// Single persistent hosting view; its size is driven explicitly by `OrbOverlay.positionChat()`.
final class BubbleHostingView<Content: View>: NSHostingView<Content> {
    override var acceptsFirstResponder: Bool { false }
}

@MainActor
final class BabybearBubblePanel: NSPanel {
    override var canBecomeKey: Bool { true }
    override var canBecomeMain: Bool { false }
    override func performClose(_ sender: Any?) { close() }
    override func cancelOperation(_ sender: Any?) { performClose(sender) }
    override func resignKey() {
        super.resignKey()
        makeFirstResponder(nil)
    }
}

/// Talk/Type halo (`route: "voice"`) and inline composer (`route: "chat"`) above Babybear.
struct BubbleView: View {
    @ObservedObject var model: ShellModel
    @ObservedObject var state: BubbleState
    let dismiss: () -> Void
    let resize: (CGSize) -> Void

    var body: some View {
        Group {
            switch state.presentation {
            case .halo?: BabybearHaloView(model: model, replies: model.replies, state: state)
            case .composer?: BabybearComposerView(model: model, state: state, dismiss: dismiss)
            case nil: Color.clear.frame(width: 1, height: 1)
            }
        }
        .fixedSize()
        .onGeometryChange(for: CGSize.self) { $0.size } action: { size in
            guard state.presentation != nil else { return }
            // Apply the measured content size after SwiftUI finishes this layout pass.
            DispatchQueue.main.async { resize(size) }
        }
    }
}

private struct BabybearHaloView: View {
    @ObservedObject var model: ShellModel
    @ObservedObject var replies: ReplyController
    @ObservedObject var state: BubbleState
    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 12) {
                CogletButton(model.state == .listening ? "Send" : "Talk", id: "chat.voice.talk",
                    registry: model.appControls, window: "chat", route: "voice", sensitive: true,
                    adapterSynchronous: false, failure: model.appControlFailure) {
                        model.ptt.toggleUICapture()
                    }
                CogletButton("Type", id: "chat.open_keyboard", registry: model.appControls,
                    window: "chat", route: "voice", failure: model.appControlFailure) {
                        state.presentation = .composer
                    }
            }
            CogletToggle("Voice replies", id: "chat.voice.voice_replies", registry: model.appControls,
                window: "chat", route: "voice", isOn: $replies.voice, failure: model.appControlFailure)
            CogletToggle("Text replies", id: "chat.voice.text_replies", registry: model.appControls,
                window: "chat", route: "voice", isOn: $replies.text, failure: model.appControlFailure)
            if replies.modes.voice, replies.modes.outputMuted {
                Text("This Mac is muted, so replies show as text.")
                    .font(.caption).foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: 160, alignment: .leading)
            }
        }
        .toggleStyle(.switch)
        .padding(14)
        .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 18, style: .continuous))
        .fixedSize()
    }
}

struct BabybearComposerView: View {
    @ObservedObject var model: ShellModel
    @ObservedObject var state: BubbleState
    let dismiss: () -> Void
    @State private var draftFocused = false
    @Environment(\.softmaxTextScale) private var scale

    /// The router takes at most 4096 UTF-8 bytes, counted on the trimmed text that `submitText` sends.
    static func isTooLong(_ draft: String) -> Bool {
        draft.trimmingCharacters(in: .whitespacesAndNewlines).utf8.count > 4096
    }

    private func sendDraft() {
        let submitted = state.draft
        guard !Self.isTooLong(submitted) else { return }
        Task { @MainActor in
            if await model.submitText(submitted), state.draft == submitted { state.draft = "" }
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if Self.isTooLong(state.draft) {
                Text("Message is too long to send. Shorten it and try again.")
                    .modifier(SoftmaxErrorText()).fixedSize(horizontal: false, vertical: true)
            } else if let error = model.textSendError {
                Text(error).modifier(SoftmaxErrorText())
            }
            ConversationDraftEditor(text: $state.draft, focused: $draftFocused, submit: sendDraft, dismiss: dismiss)
                .frame(maxWidth: .infinity)
                .coglet(id: "chat.draft", registry: model.appControls, window: "chat", route: "chat", role: "text_editor",
                    label: "Message draft", verbs: ["type_text"], value: {
                        .map([.init("kind", .text("text")), .init("value", .text(state.draft))])
                    }, focus: { draftFocused = true; return true },
                    focused: { ConversationDraftEditor.draftIsFirstResponder() },
                    failure: model.appControlFailure, invoke: { args in
                        guard case .map(let fields) = args,
                              let field = fields.first(where: { $0.key == "value" }), case .text(let text) = field.value else {
                            throw ControlRegistryFailure.unsupported
                        }
                        state.draft = text
                    })
            HStack {
                statusAction
                Spacer(minLength: 0)
                CogletButton(model.state == .listening ? "Send voice" : "Talk", id: "chat.composer.talk",
                    registry: model.appControls, window: "chat", route: "chat", sensitive: true,
                    adapterSynchronous: false, failure: model.appControlFailure) { model.ptt.toggleUICapture() }
                CogletButton("Send", id: "chat.send", registry: model.appControls, window: "chat", route: "chat",
                    adapterSynchronous: false, failure: model.appControlFailure) { sendDraft() }
                    .disabled(!model.canSendText || state.draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                        || Self.isTooLong(state.draft))
            }
        }
        .padding(14)
        .frame(width: scale > 1 ? 368 : 320)
        .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 18, style: .continuous))
        .fixedSize(horizontal: true, vertical: true)
    }

    /// At most one prioritized status action: pair router, then runtime, then microphone.
    @ViewBuilder private var statusAction: some View {
        if !model.routerConnected {
            CogletButton("Pair in Settings…", id: "chat.pair_router", registry: model.appControls,
                window: "chat", route: "chat", failure: model.appControlFailure) { model.routeConnections?() }
        } else if model.hubConnection?.conversationDestination != .remote && !model.runtime.canSubmitTranscript {
            CogletButton("Runtime unavailable — Open Settings…", id: "chat.runtime_settings",
                registry: model.appControls, window: "chat", route: "chat",
                failure: model.appControlFailure) { model.routeConnections?() }
        } else if model.permissions.microphone == .notDetermined {
            CogletAsyncButton("Allow Microphone", id: "chat.voice.allow_microphone", registry: model.appControls,
                window: "chat", route: "chat", sensitive: true,
                failure: model.appControlFailure) { context in try await model.requestMicrophone(context: context) }
        } else if model.permissions.microphone != .granted {
            CogletButton("Microphone Settings", id: "chat.voice.microphone_settings", registry: model.appControls,
                window: "chat", route: "chat", sensitive: true, adapterSynchronous: false,
                failure: model.appControlFailure) { model.openPrivacy("Privacy_Microphone") }
        }
    }
}

struct MicrophoneControls: View {
    @ObservedObject var model: ShellModel
    let window: String
    let route: String
    let idPrefix: String
    @ViewBuilder private var permissionButtons: some View {
        CogletButton("Microphone Settings", id: "\(idPrefix).microphone_settings", registry: model.appControls,
            window: window, route: route, sensitive: true, adapterSynchronous: false,
            failure: model.appControlFailure) { model.openPrivacy("Privacy_Microphone") }
        CogletButton("Refresh Permissions", id: "\(idPrefix).refresh_permissions", registry: model.appControls,
            window: window, route: route, failure: model.appControlFailure) { model.refreshPermissions() }
    }
    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("Microphone: \(model.permissions.microphone.displayLabel)")
            if let guidance = model.permissions.microphone.microphoneGuidance {
                Text(guidance).modifier(SoftmaxErrorText()).fixedSize(horizontal: false, vertical: true)
            }
            if model.permissions.microphone == .notDetermined {
                CogletAsyncButton("Allow Microphone", id: "\(idPrefix).allow_microphone", registry: model.appControls,
                    window: window, route: route, sensitive: true,
                    failure: model.appControlFailure) { context in try await model.requestMicrophone(context: context) }
            }
            ViewThatFits(in: .horizontal) {
                HStack { permissionButtons }
                VStack(alignment: .leading) { permissionButtons }
            }
        }
    }
}
