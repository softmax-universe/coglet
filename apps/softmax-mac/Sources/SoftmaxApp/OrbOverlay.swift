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
    private var orb: NSPanel?
    private var chat: NSPanel?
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
            onChange?()
            return
        }
        if orb == nil {
            let panel = NSPanel(contentRect: CGRect(x: 0, y: 0, width: 68, height: 68),
                                styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
            panel.title = "Softmax Orb"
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
        positionChat()
    }

    private func screen(for panel: NSPanel) -> NSScreen? {
        let center = CGPoint(x: panel.frame.midX, y: panel.frame.midY)
        return NSScreen.screens.first { $0.frame.contains(center) } ?? NSScreen.main
    }

    func positionChat() {
        guard let chat else { return }
        let anchor = conversationAnchor?() ?? orb?.frame
        guard let anchor, let screen = NSScreen.screens.first(where: { $0.frame.contains(CGPoint(x: anchor.midX, y: anchor.midY)) }) ?? NSScreen.main else { return }
        chat.setFrame(OrbGeometry.chatFrame(orb: anchor, in: screen.visibleFrame), display: true)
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
            model.cancelHubConversation(); model.ptt.cancel()
            onChange?()
        } else { showChat(voice: false) }
    }

    func orderConversationBehind(_ settings: NSWindow) {
        guard let chat, chat.isVisible else { return }
        chat.level = settings.level
        chat.order(.below, relativeTo: settings.windowNumber)
    }

    func showChat(voice _: Bool, activate: Bool = true) {
        // All entry paths converge on one presentation and one control route.
        // `voice` remains an internal caller hint, never a separate mode.
        model.refreshPermissions()
        if chat == nil {
            let panel = NSPanel(contentRect: CGRect(x: 0, y: 0, width: 408, height: 548),
                                styleMask: [.titled, .closable], backing: .buffered, defer: false)
            panel.title = "Softmax Conversation"
            panel.delegate = self
            panel.identifier = NSUserInterfaceItemIdentifier("softmax.chat")
            panel.hidesOnDeactivate = false
            panel.isReleasedWhenClosed = false
            panel.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
            panel.contentView = NSHostingView(rootView: SoftmaxWindowRoot { ConversationView(model: model) })
            panel.center()
            SoftmaxWindowExclusionRegistry.shared.register(panel)
            chat = panel
        }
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

    func windowWillClose(_ notification: Notification) {
        model.faceHost.setConversationVisible(false)
        model.cancelHubConversation(); model.ptt.cancel()
        do { try chatControls.invalidate() }
        catch { model.appControlFailure(.exhausted) }
        Task { @MainActor [weak self] in self?.onChange?() }
    }

    func synchronizeControls() {
        do {
            try chatControls.synchronize(window: chat, id: "chat",
                route: "chat")
        } catch { model.appControlFailure(.invalidRegistration) }
    }
}

/// The renderer, draft and voice controls share a window and never switch modes.
struct ConversationView: View {
    @ObservedObject var model: ShellModel
    @State private var draft = ""
    @State private var draftFocused = false

    private func sendDraft() {
        let submitted = draft
        Task { @MainActor in
            if await model.submitText(submitted), draft == submitted { draft = "" }
        }
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                HStack {
                    VStack(alignment: .leading) {
                        Text("Cogent").font(.title2)
                        Text(model.state.rawValue.capitalized)
                    }
                    Spacer()
                    CogletMenuButton(id: "chat.menu", label: "Conversation actions", symbol: "ellipsis.circle",
                        registry: model.appControls, window: "chat", route: "chat", items: [
                            .init(id: "chat.clear_draft", title: "Clear draft") { draft = "" },
                            .init(id: "chat.hide_orb", title: "Hide orb") { model.orbEnabled = false }
                        ], failure: model.appControlFailure).fixedSize()
                }
                if !model.routerConnected {
                    HStack {
                        Text("Router offline").font(.callout)
                        CogletButton("Pair in Settings…", id: "chat.pair_router", registry: model.appControls,
                            window: "chat", route: "chat", failure: model.appControlFailure) {
                                model.routeConnections?()
                            }
                    }
                } else if model.hubConnection?.conversationDestination != .remote && !model.runtime.canSubmitTranscript {
                    CogletButton("Runtime unavailable — Open Settings…", id: "chat.runtime_settings",
                        registry: model.appControls, window: "chat", route: "chat",
                        failure: model.appControlFailure) { model.routeConnections?() }
                }
                ForEach(Array(model.conversationTurns.enumerated()), id: \.offset) { _, text in
                    VStack(alignment: .leading, spacing: 4) {
                        Text("You").font(.caption).foregroundStyle(.secondary)
                        Text(text).textSelection(.enabled)
                    }
                }
                if let error = model.textSendError { Text(error).modifier(SoftmaxErrorText()) }
                ConversationDraftEditor(text: $draft, focused: $draftFocused, submit: sendDraft)
                    .frame(height: 80)
                    .coglet(id: "chat.draft", registry: model.appControls, window: "chat", route: "chat", role: "text_editor",
                        label: "Message draft", verbs: ["type_text"], value: {
                            .map([.init("kind", .text("text")), .init("value", .text(draft))])
                        }, focus: { draftFocused = true; return true }, focused: { draftFocused },
                        failure: model.appControlFailure, invoke: { args in
                            guard case .map(let fields) = args,
                                  let field = fields.first(where: { $0.key == "value" }), case .text(let text) = field.value else {
                                throw ControlRegistryFailure.unsupported
                            }
                            draft = text
                        })
                CogletButton("Send", id: "chat.send", registry: model.appControls, window: "chat", route: "chat",
                    adapterSynchronous: false, failure: model.appControlFailure) { sendDraft() }
                    .disabled(!model.canSendText || draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                Divider()
                Text("Push-to-talk · \(model.hotkeyName)")
                HStack {
                    CogletButton(model.state == .listening ? "Send voice" : "Start talking", id: "chat.voice.talk",
                        registry: model.appControls, window: "chat", route: "chat", sensitive: true,
                        adapterSynchronous: false, failure: model.appControlFailure) {
                            if model.state == .listening && !model.toggleMode {
                                model.ptt.handle(.release)
                            } else {
                                model.ptt.handle(.press)
                                // Toggle mode needs a balanced key pair; hold mode
                                // finishes on Send voice or the global key release.
                                if model.toggleMode { model.ptt.handle(.release) }
                            }
                        }
                    if model.state == .listening || model.state == .speaking {
                        CogletButton("Stop", id: "chat.voice.stop", registry: model.appControls, window: "chat", route: "chat",
                            failure: model.appControlFailure) { model.faceHost.cancel() }
                    }
                }
                if model.permissions.microphone != .granted {
                    ConversationMicrophonePrompt(model: model)
                }
            }.padding(20)
        }.frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

private struct ConversationMicrophonePrompt: View {
    @ObservedObject var model: ShellModel
    var body: some View {
        HStack {
            Text("Microphone access needed").font(.callout)
            if model.permissions.microphone == .notDetermined {
                CogletAsyncButton("Allow Microphone", id: "chat.voice.allow_microphone", registry: model.appControls,
                    window: "chat", route: "chat", sensitive: true,
                    failure: model.appControlFailure) { context in try await model.requestMicrophone(context: context) }
            } else {
                CogletButton("Microphone Settings", id: "chat.voice.microphone_settings", registry: model.appControls,
                    window: "chat", route: "chat", sensitive: true, adapterSynchronous: false,
                    failure: model.appControlFailure) { model.openPrivacy("Privacy_Microphone") }
            }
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
