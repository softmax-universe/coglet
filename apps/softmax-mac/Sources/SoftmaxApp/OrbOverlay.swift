import AppKit
import Combine
import SwiftUI
import SoftmaxRuntime
import SoftmaxCore
import SoftmaxAppSurface
import FaceMac
import ColorSync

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
    private lazy var listeningThought = ListeningThoughtBubble(model: model) { [weak self] in
        guard let self, let anchor = conversationAnchor?() ?? orbFrame else { return nil }
        // Stack above whatever already sits over the bear.
        return [chatFrame, overheadObstructionFrame?()].compactMap { $0 }.reduce(anchor) { $0.union($1) }
    }
    private var orb: NSPanel?
    private var chat: NSPanel?
    private var elsewhere: AnyCancellable?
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

    struct Screens {
        var all: [OrbScreen]
        var main: OrbScreen?

        @MainActor static var current: Screens {
            Screens(all: NSScreen.screens.map(orbScreen), main: NSScreen.main.map(orbScreen))
        }

        @MainActor private static func orbScreen(_ screen: NSScreen) -> OrbScreen {
            // The display number can change across restarts; its UUID does not.
            let number = screen.deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as? NSNumber
            let uuid = number.flatMap { CGDisplayCreateUUIDFromDisplayID($0.uint32Value)?.takeRetainedValue() }
            let display = uuid.map { CFUUIDCreateString(nil, $0) as String } ?? number?.stringValue ?? ""
            return OrbScreen(display: display, frame: screen.frame, visibleFrame: screen.visibleFrame)
        }
    }
    private let screens: @MainActor () -> Screens
    /// Nil in a testing shell, which must not touch the person's saved spot.
    private let preferences: OrbPreferences?

    init(model: ShellModel, preferences: OrbPreferences? = nil,
         screens: @escaping @MainActor () -> Screens = { .current }) {
        self.model = model
        self.preferences = preferences ?? (model.testing ? nil : OrbPreferences())
        self.screens = screens
        super.init()
        _ = listeningThought
        elsewhere = model.faceHost.elsewhere.sink { [weak self] away in
            self?.orb?.contentView?.isHidden = away
            self?.orb?.ignoresMouseEvents = away
            if away { self?.listeningThought.hide() }
            self?.onChange?()
        }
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
            model.stopHandsFree()
            retireControls()
            listeningThought.hide()
            orb?.orderOut(nil)
            model.faceHost.setOrbVisible(false)
            chat?.orderOut(nil)
            model.faceHost.setConversationVisible(false)
            model.handsFree = false; model.cancelHubConversation(); model.ptt.cancel()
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
            button.onDrop = { [weak self] in self?.drop() }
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
            button.isHidden = model.faceHost.elsewhere.value
            panel.ignoresMouseEvents = model.faceHost.elsewhere.value
            if let origin = initialOrigin() { panel.setFrameOrigin(origin) }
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

    private func initialOrigin() -> CGPoint? {
        let screens = screens()
        if let saved = preferences?.placement, let origin = OrbGeometry.restored(saved, on: screens.all) {
            return origin
        }
        return screens.main.map { CGPoint(x: $0.visibleFrame.maxX - 168, y: $0.visibleFrame.minY + 100) }
    }

    /// Only a drag is saved: a display change moves the orb without forgetting where it was put.
    private func drop() {
        snap()
        guard let orb, let screen = screen(for: orb) else { return }
        preferences?.placement = OrbGeometry.placement(of: orb.frame.origin, on: screen)
    }

    private func snap() {
        guard let orb, let screen = screen(for: orb) else { return }
        orb.setFrameOrigin(OrbGeometry.snapped(orb.frame.origin, in: screen.visibleFrame))
        onGeometryChange?()
        positionChat()
    }

    private func screen(for panel: NSPanel) -> OrbScreen? {
        let center = CGPoint(x: panel.frame.midX, y: panel.frame.midY)
        let screens = screens()
        return screens.all.first { $0.frame.contains(center) } ?? screens.main
    }

    func positionChat() {
        defer { listeningThought.position() }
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
        // Escape closes only the presentation; a second Escape stops the turn.
        hideChat()
        bubble.presentation = nil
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
            // Unfinished setup keeps the keyboard unless the user asked for this conversation.
            panel.allowsKeyboardFocus = { [weak bubble, weak model] in bubble?.takesKeyboard == true || model?.state != .onboarding }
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
        if typing {
            // A nonactivating composer must not leave a delayed draft-focus request
            // that can steal the first responder from unfinished onboarding.
            if activate { bubble.focusRequest += 1 }
            else { bubble.focusRequest = 0 }
        }
        bubble.takesKeyboard = activate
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
    /// Each explicit Type request also refocuses an already-open composer.
    @Published var focusRequest = 0
    /// Set by each `showChat`: true for an explicit open, false for a nonactivating one.
    var takesKeyboard = false
    /// The typed, unsent message. It outlives the composer view and is never written to disk.
    @Published var draft = ""
    @Published var attachment: ConversationImagePaste?
    @Published var imageError: String?

    typealias ImageDecoder = @Sendable (ConversationImagePaste.Input) async throws -> ConversationImagePaste.Decoded
    private let imageDecoder: ImageDecoder
    private(set) var imagePasteRequest: UUID?
    private(set) var imagePasteTask: Task<Void, Never>?

    init(imageDecoder: @escaping ImageDecoder = { try $0.load() }) {
        self.imageDecoder = imageDecoder
    }

    func pasteImage(_ board: NSPasteboard) -> Bool {
        // Even a failed/new text paste supersedes an older in-flight image paste.
        imagePasteRequest = UUID()
        let request = imagePasteRequest
        do {
            guard let input = try ConversationImagePaste.capture(board) else { imageError = nil; return false }
            imageError = nil
            let decode = imageDecoder
            imagePasteTask = Task { @MainActor [weak self] in
                do {
                    let decoded = try await Task.detached(priority: .userInitiated) {
                        try await decode(input)
                    }.value
                    guard let self, self.imagePasteRequest == request else { return }
                    self.attachment = ConversationImagePaste(decoded: decoded)
                    self.imageError = nil
                } catch {
                    guard let self, self.imagePasteRequest == request else { return }
                    self.imageError = (error as? LocalizedError)?.errorDescription ?? "Image could not be read."
                }
            }
        } catch { imageError = (error as? LocalizedError)?.errorDescription ?? "Image could not be read." }
        return true
    }

    func removeImage() { imagePasteRequest = nil; attachment = nil; imageError = nil }

    func imageSendCompleted(request: UUID?, attachmentID: UUID?) {
        // A successful send retires pending work that belonged to that draft, but
        // must not remove a newer explicit paste made while submission was awaiting.
        if imagePasteRequest == request { removeImage() }
        else if attachmentID != nil, attachment?.id == attachmentID { attachment = nil }
    }
}

/// Single persistent hosting view; its size is driven explicitly by `OrbOverlay.positionChat()`.
final class BubbleHostingView<Content: View>: NSHostingView<Content> {
    override var acceptsFirstResponder: Bool { false }
}

@MainActor
final class BabybearBubblePanel: NSPanel {
    var allowsKeyboardFocus: () -> Bool = { true }
    override var canBecomeKey: Bool { allowsKeyboardFocus() }
    override func makeFirstResponder(_ responder: NSResponder?) -> Bool {
        // AppKit reports success when a responder refuses and the window takes over.
        if let editor = responder as? ConversationDraftEditor.DraftTextView, !editor.acceptsFirstResponder { return false }
        return super.makeFirstResponder(responder)
    }
    override var canBecomeMain: Bool { false }
    override func performClose(_ sender: Any?) { close() }
    override func cancelOperation(_ sender: Any?) { performClose(sender) }
    override func resignKey() {
        super.resignKey()
        _ = makeFirstResponder(nil)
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

/// The composer's rows at the bubble's content width, wider only when a single footer
/// button needs it: a native button truncates its title rather than wrapping it.
private struct ComposerColumnLayout: Layout {
    let width: CGFloat
    private let spacing: CGFloat = 8

    /// The footer is the last row. Its minimum width is that of its widest row of buttons.
    private func fittingWidth(_ subviews: Subviews) -> CGFloat {
        max(width, subviews.last?.sizeThatFits(.zero).width ?? 0)
    }

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let fitting = fittingWidth(subviews)
        let row = ProposedViewSize(width: fitting, height: nil)
        let height = subviews.reduce(0) { $0 + $1.sizeThatFits(row).height }
        return CGSize(width: fitting, height: height + spacing * CGFloat(max(0, subviews.count - 1)))
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        let row = ProposedViewSize(width: bounds.width, height: nil)
        var y = bounds.minY
        for subview in subviews {
            subview.place(at: CGPoint(x: bounds.minX, y: y), anchor: .topLeading, proposal: row)
            y += subview.sizeThatFits(row).height + spacing
        }
    }
}

/// The last two subviews are Talk and Send, kept together at the trailing edge. A recovery
/// action before them shares their row when all fit at full size, else it takes its own row.
/// Buttons are only moved, never remounted, so their control registrations stay.
private struct ComposerFooterLayout: Layout {
    private let spacing: CGFloat = 8

    private func arrange(_ width: CGFloat?, _ subviews: Subviews) -> (size: CGSize, frames: [CGRect]) {
        let sizes = subviews.map { $0.sizeThatFits(.unspecified) }
        let actions = sizes.dropLast(2), controls = sizes.suffix(2)
        let controlsWidth = controls.reduce(0) { $0 + $1.width } + spacing * CGFloat(max(0, controls.count - 1))
        let controlsHeight = controls.map(\.height).max() ?? 0
        let action = actions.first
        let oneRow = (action.map { $0.width + spacing } ?? 0) + controlsWidth
        let fitting = max(width ?? oneRow, action?.width ?? 0, controlsWidth)
        let stacked = action != nil && oneRow > fitting
        let top = stacked ? (action?.height ?? 0) + spacing : 0
        let rowHeight = stacked ? controlsHeight : max(controlsHeight, action?.height ?? 0)
        var frames: [CGRect] = []
        if let action {
            frames.append(CGRect(origin: CGPoint(x: 0, y: stacked ? 0 : (rowHeight - action.height) / 2), size: action))
        }
        var x = fitting - controlsWidth
        for size in controls {
            frames.append(CGRect(origin: CGPoint(x: x, y: top + (rowHeight - size.height) / 2), size: size))
            x += size.width + spacing
        }
        return (CGSize(width: fitting, height: top + rowHeight), frames)
    }

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        arrange(proposal.width, subviews).size
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        for (subview, frame) in zip(subviews, arrange(bounds.width, subviews).frames) {
            subview.place(at: CGPoint(x: bounds.minX + frame.minX, y: bounds.minY + frame.minY),
                          anchor: .topLeading, proposal: ProposedViewSize(frame.size))
        }
    }
}

/// Reports where a composer part is drawn, for the native layout tests.
private struct ComposerFrameReport: ViewModifier {
    let id: String
    let report: ((String, CGRect) -> Void)?
    func body(content: Content) -> some View {
        content.onGeometryChange(for: CGRect.self) { $0.frame(in: .named("babybear.composer")) } action: {
            report?(id, $0)
        }
    }
}

struct BabybearComposerView: View {
    @ObservedObject var model: ShellModel
    @ObservedObject var state: BubbleState
    let dismiss: () -> Void
    /// Frames of the bubble, the draft and each button, by control ID.
    var frameChanged: ((String, CGRect) -> Void)? = nil
    @State private var draftFocused = false
    @Environment(\.softmaxTextScale) private var scale

    /// The router takes at most 4096 UTF-8 bytes, counted on the trimmed text that `submitText` sends.
    static func isTooLong(_ draft: String) -> Bool {
        draft.trimmingCharacters(in: .whitespacesAndNewlines).utf8.count > 4096
    }

    private func sendDraft() {
        let submitted = state.draft
        let image = state.attachment
        let imageRequest = state.imagePasteRequest
        guard !Self.isTooLong(submitted) else { return }
        Task { @MainActor in
            if await model.submitText(submitted, image: image?.image) {
                if state.draft == submitted { state.draft = "" }
                state.imageSendCompleted(request: imageRequest, attachmentID: image?.id)
            }
        }
    }

    var body: some View {
        ComposerColumnLayout(width: (scale > 1 ? 368 : 320) - 28) {
            if Self.isTooLong(state.draft) {
                Text("Message is too long to send. Shorten it and try again.")
                    .modifier(SoftmaxErrorText()).fixedSize(horizontal: false, vertical: true)
            } else if let error = model.textSendError {
                Text(error).modifier(SoftmaxErrorText())
            }
            if let error = state.imageError {
                Text(error).modifier(SoftmaxErrorText()).fixedSize(horizontal: false, vertical: true)
            }
            if let attachment = state.attachment {
                HStack(spacing: 12) {
                    Image(nsImage: attachment.thumbnail).resizable().scaledToFit()
                        .frame(width: 72 * scale, height: 64 * scale)
                        .accessibilityLabel("Attached image")
                    Button("Remove image", action: state.removeImage)
                        .accessibilityIdentifier("chat.image.remove")
                        .modifier(ComposerFrameReport(id: "chat.image.remove", report: frameChanged))
                }
                .modifier(ComposerFrameReport(id: "chat.image", report: frameChanged))
            }
            ConversationDraftEditor(text: $state.draft, focused: $draftFocused, submit: sendDraft, dismiss: dismiss, pasteImage: state.pasteImage,
                                    allowsDraftFocus: { state.takesKeyboard || model.state != .onboarding })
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
                .modifier(ComposerFrameReport(id: "chat.draft", report: frameChanged))
            ComposerFooterLayout {
                statusAction
                CogletButton(model.state == .listening ? "Send voice" : "Talk", id: "chat.composer.talk",
                    registry: model.appControls, window: "chat", route: "chat", sensitive: true,
                    adapterSynchronous: false, failure: model.appControlFailure) { model.ptt.toggleUICapture() }
                    .modifier(ComposerFrameReport(id: "chat.composer.talk", report: frameChanged))
                CogletButton("Send", id: "chat.send", registry: model.appControls, window: "chat", route: "chat",
                    adapterSynchronous: false, failure: model.appControlFailure) { sendDraft() }
                    .disabled(!model.canSendText || (state.attachment == nil && state.draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                        || Self.isTooLong(state.draft))
                    .modifier(ComposerFrameReport(id: "chat.send", report: frameChanged))
            }
        }
        .padding(14)
        .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 18, style: .continuous))
        .modifier(ComposerFrameReport(id: "bubble", report: frameChanged))
        .coordinateSpace(.named("babybear.composer"))
        .onAppear { if state.focusRequest > 0 { draftFocused = true } }
        .onChange(of: state.focusRequest) {
            draftFocused = false
            DispatchQueue.main.async { draftFocused = state.focusRequest > 0 && model.state != .onboarding }
        }
        .fixedSize(horizontal: true, vertical: true)
    }

    private var runtimeActionTitle: String {
        switch model.runtime.state {
        case .error: "Runtime error — Open Connections…"
        case .stopped: "Runtime stopped — Open Connections…"
        case .running: "Runtime not ready — Connections…"
        }
    }

    /// At most one prioritized status action: pair router, then runtime, then microphone.
    @ViewBuilder private var statusAction: some View {
        if !model.routerConnected {
            CogletButton(model.hubConnection?.pairing == nil ? "Pair in Settings…" : "Router offline — Open Connections…",
                id: "chat.pair_router", registry: model.appControls,
                window: "chat", route: "chat", failure: model.appControlFailure) { model.routeConnections?() }
                .modifier(ComposerFrameReport(id: "chat.pair_router", report: frameChanged))
        } else if model.hubConnection?.conversationDestination != .remote && !model.runtime.canSubmitTranscript {
            CogletButton(runtimeActionTitle,
                id: "chat.runtime_settings",
                registry: model.appControls, window: "chat", route: "chat",
                failure: model.appControlFailure) { model.routeConnections?() }
                .modifier(ComposerFrameReport(id: "chat.runtime_settings", report: frameChanged))
        } else if model.permissions.microphone == .notDetermined {
            CogletAsyncButton("Allow Microphone", id: "chat.voice.allow_microphone", registry: model.appControls,
                window: "chat", route: "chat", sensitive: true,
                failure: model.appControlFailure) { context in try await model.requestMicrophone(context: context) }
                .modifier(ComposerFrameReport(id: "chat.voice.allow_microphone", report: frameChanged))
        } else if model.permissions.microphone != .granted {
            CogletButton("Microphone Settings", id: "chat.voice.microphone_settings", registry: model.appControls,
                window: "chat", route: "chat", sensitive: true, adapterSynchronous: false,
                failure: model.appControlFailure) { model.openPrivacy("Privacy_Microphone") }
                .modifier(ComposerFrameReport(id: "chat.voice.microphone_settings", report: frameChanged))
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
