import AppKit
import SwiftUI
import Combine
import SoftmaxCore
import FaceMac
import BabybearFace
import SoftmaxRuntime
import SoftmaxAppSurface

/// Product renderer for admitted runtime actions; this host grants no authority.
@MainActor
final class FaceHost: ObservableObject {
    let driver: any FaceDriver
    let looks: BearLooks
    let speech: FaceSpeechSink
    let observedPlayback: ObservedFacePlayback
    private lazy var realtimeAudio = RealtimeSpeechQueue(speech: speech) { [unowned self] in
        shell?.realtimeVoice?.session.playbackBegan()
        return beginSpeech()
    }
    @Published var presenceBadge: BearForeheadBadge?
    /// Drives the app icons floating above the head (`DomainUpdateBubblesOverlay`).
    @Published var appContext = CompanionAppContext()
    @Published var pendingDomainUpdates: [HubPendingDomainUpdate] = [] {
        didSet { if pendingDomainUpdates != oldValue { updateFromShell() } }
    }
    @Published var liveMicrophone = false
    @Published private(set) var voiceCues = VoiceCues()
    @Published var revision = 0
    @Published var compact = false
    @Published private(set) var voiceStatus: String?
    /// No working router: Babybear renders injured (head-wrap + dazed eyes) until it connects.
    @Published private(set) var routerInjured = false
    /// True only while the Face panel is on screen; hidden panels keep their hosting view.
    @Published private(set) var visible = false
    /// Ends timed expressions while a face is on screen.
    private var timer: Timer?
    /// Follows playback. Runs only while speech plays, whether or not a face is showing.
    private var speechClock: Timer?
    /// How long an unfinished reply stays quiet before the face thinks again. Longer than a gap between sentences.
    var quietGrace: Duration = .milliseconds(700)
    /// One pending wait, only while an unfinished reply is quiet.
    private var quietWait: Task<Void, Never>?
    private var quietTooLong = false
    private var conversationVisible = false
    private var orbVisible = false
    /// Another face has the person. Sends each change once the new value is in place.
    let elsewhere = CurrentValueSubject<Bool, Never>(false)
    var renderingActive: Bool { timer != nil }
    var speechClockRunning: Bool { speechClock != nil }
    private let playback: FacePlaybackSession
    private let runtimeSpeech: RuntimeSpeechPlayback
    let hubConversation: HubConversationPlayback
    private var runtimeStream: String?
    private var runtimeSilent = false
    private weak var shell: ShellModel?
    init(shell: ShellModel, driver: any FaceDriver = LocalFaceDriver(),
         playbackDevice: (any FacePlaybackDevice)? = nil) {
        self.shell = shell; self.driver = driver; looks = shell.bears
        observedPlayback = ObservedFacePlayback(device: playbackDevice ?? shell.captureModePlayback)
        speech = FaceSpeechSink(device: observedPlayback)
        playback = FacePlaybackSession(ptt: shell.ptt, speech: speech)
        runtimeSpeech = RuntimeSpeechPlayback(session: playback, synthesis: AppleSpeechSynthesis())
        hubConversation = HubConversationPlayback(speech: runtimeSpeech, driver: driver)
        routerInjured = !shell.hasWorkingRouter(hasCompanionPresence: false)
        driver.onChange = { [weak self] in self?.revision &+= 1 }
        speech.onChange = { [weak self] in
            guard let self, self.speech.active else { return }
            self.driver.setState(.speaking(level: self.speech.level))
        }
        playback.onBegin = { [weak self] in self?.startSpeechClock() }
        playback.onFinish = { [weak self] in
            self?.restartQuietGrace()
            self?.showRestingState()
        }
        // Preserve RuntimeSpeechPlayback's receipt owner on the shared sink.
        let runtimeResult = playback.onResult
        playback.onResult = { [weak self, weak shell] cancelled in
            guard self?.realtimeAudio.playbackEnded(cancelled: cancelled) != false else { return }
            shell?.realtimeVoice?.session.playbackEnded(cancelled: cancelled)
            runtimeResult?(cancelled)
        }
        // Proactive (hub-initiated) speech never clobbers onboarding, mic capture, local STT,
        // Realtime/Live sessions or local runtime speech.
        hubConversation.allowProactive = { [weak self, weak shell] in
            guard let self, let shell else { return false }
            // Text on screen is still being read; a rejected update waits as a dot on its app's icon.
            // A reminder gives way and comes back, so it holds nothing up.
            let presenter = shell.replies.presenter
            guard shell.replies.modes.speaks || presenter.visibleText == nil || presenter.isShowingReminder else { return false }
            return !self.elsewhere.value && shell.state != .onboarding && shell.ptt.state == .idle && !self.speech.active
                && !self.realtimeAudio.active && shell.realtimeVoice?.session.isTurnActive != true
        }
        hubConversation.onTurnChanged = { [weak self, weak shell] in
            if let shell, let local = shell.localBrowserScroll, self?.hubConversation.turn != local.turn {
                shell.retireLocalScroll()
            }
            shell?.browserTurnTools.turnChanged()
            if self?.hubConversation.turn == nil { shell?.replies.presenter.finish() }
        }
        hubConversation.onAwaitingReplyChanged = { [weak self] in self?.updateFromShell() }
        hubConversation.onReplyProgress = { [weak self] in self?.restartQuietGrace() }
        hubConversation.speaks = { [weak self, weak shell] in
            self?.elsewhere.value != true && (shell?.replies.modes.speaks ?? true)
        }
        hubConversation.onText = { [weak shell] turn, text, chunk in
            shell?.replies.presenter.set(text, chunk: chunk, turn: turn)
        }
        hubConversation.onAudioOnly = { [weak shell] turn in
            shell?.replies.presenter.set(ReplyPresenter.audioOnlyNotice, chunk: .max, turn: turn)
        }
        hubConversation.onProactiveRejected = { [weak shell] id in shell?.hubConnection?.conversationCancel(turnID: id) }
        hubConversation.onProactiveBegin = { [weak shell] in
            shell?.permissionRecovery.dismiss()
            shell?.onProactiveFaceActivity?()
        }
        hubConversation.onFailure = { [weak shell] in shell?.recordVoiceTurnFailed(VoiceNotices.stopped) }
    }
    func perform(_ action: RuntimeAction, completion: @escaping (String?) -> Void) {
        switch action.capability {
        case "speech.speak_chunk":
            guard let text = action.text, let stream = action.stream, let chunk = action.chunk else {
                completion("invalid_argument"); return
            }
            speakRuntimeChunk(text, stream: stream, chunk: chunk, action: action, completion: completion)
        case "expression.set_expression":
            guard let name = action.expression, let intensity = action.intensity, intensity <= 1000,
                  let duration = action.durationMS, duration <= 60000 else { completion("invalid_argument"); return }
            do {
                try driver.setExpression(name, intensity: Int(intensity), durationMS: Int(duration))
                completion(nil)
            } catch { completion("invalid_argument") }
        default: completion("unavailable")
        }
    }
    /// Playback needs contiguous chunks, so a stream that starts silent stays silent.
    private func speakRuntimeChunk(_ text: String, stream: String, chunk: UInt64, action: RuntimeAction,
                                   completion: @escaping (String?) -> Void) {
        guard !text.isEmpty, text.utf8.count <= 4096 else { completion("invalid_argument"); return }
        let replies = shell?.replies
        if stream != runtimeStream { runtimeStream = stream; runtimeSilent = elsewhere.value || replies?.modes.speaks == false }
        replies?.presenter.set(text, chunk: chunk, turn: stream)
        guard !runtimeSilent else {
            replies?.presenter.finish(stream)
            completion(nil)
            return
        }
        runtimeSpeech.enqueue(text: text, stream: stream, chunk: chunk, final: action.final, deadline: action.deadline) { error in
            replies?.presenter.finish(stream)
            completion(error)
        }
    }
    /// Face arbitration: while another face has the person, this one neither draws, listens nor
    /// speaks. A reply under way stays text; hands-free switches off and ends its turn.
    func setElsewhere(_ away: Bool) {
        guard elsewhere.value != away else { return }
        shell?.ptt.suppressed = away
        if away {
            if shell?.handsFree == true { shell?.handsFree = false }
            silenceReply()
        }
        elsewhere.send(away)
    }
    /// Voice was switched off: stop talking now, but keep the words coming.
    func silenceReply() {
        shell?.realtimeVoice?.silenceReply()
        hubConversation.silenceCurrentTurn()
        if runtimeStream != nil { runtimeSilent = true; runtimeSpeech.stop() }
        if realtimeAudio.active { stopRealtime() }
    }
    func stopRuntimeOutput() { runtimeSpeech.stop(); driver.reset(); showRestingState() }
    /// Neither listening nor speaking: thinking while the person waits for the router, before its first
    /// words or during a long pause in an unfinished reply, else idle.
    private func showRestingState() {
        let working = hubConversation.awaitingReply || (quietTooLong && hubConversation.replyUnfinished)
        driver.setState(working ? .thinking : .idle)
    }
    /// Starts the quiet period over, after reply progress or the end of playback.
    private func restartQuietGrace() {
        quietWait?.cancel(); quietWait = nil
        if quietTooLong { quietTooLong = false; updateFromShell() }
        guard hubConversation.replyUnfinished, !speech.active else { return }
        quietWait = Task { [weak self, quietGrace] in
            try? await Task.sleep(for: quietGrace)
            // Playback that is still running restarts the wait when it finishes.
            guard !Task.isCancelled, let self, !self.speech.active else { return }
            self.quietTooLong = true
            self.updateFromShell()
        }
    }
    func beginSpeech() -> UUID {
        driver.reset()
        let token = playback.begin()
        shell?.stopFacePlayback = { [weak self] in self?.stopRealtime() }
        return token
    }
    func enqueueRealtime(_ frames: [PCMFrame]) throws {
        try realtimeAudio.enqueue(frames)
    }
    func finishRealtime() {
        do { try realtimeAudio.finish() }
        catch { shell?.realtimeVoice?.session.playbackFailed() }
    }
    func stopRealtime() { realtimeAudio.cancel() }
    func retireRealtime() { if realtimeAudio.active { stopRealtime() } }
    /// Option key-down: show `.listening` on the first rendered frame, before
    /// audio start completes. A failed start fires onTalkChange ->
    /// updateFromShell(), which resets the driver to `.idle` with voiceStatus.
    func primeListening() {
        guard !speech.active else { return }
        voiceStatus = nil
        driver.setState(.listening(level: 0))
    }
    /// The network-free design fixture has no router, which would draw the injured
    /// offline bear over every idle expression. Snapshots render a healthy one.
    func healRouterForDesignSnapshot() { routerInjured = false }
    func updateFromShell() {
        guard let shell else { return }
        if routerInjured != shell.shouldShowRouterInjured { routerInjured = shell.shouldShowRouterInjured }
        switch shell.talkState {
        case .error: voiceStatus = "Audio stopped · check Settings"
        case .offline: voiceStatus = "Hub disconnected · check Settings"
        default: voiceStatus = nil
        }
        guard !speech.active else { return }
        switch shell.state {
        case .listening: driver.setState(.listening(level: Double(shell.level)))
        case .thinking: driver.setState(.thinking)
        default: showRestingState()
        }
    }
    func setVisible(_ visible: Bool) {
        if self.visible != visible { self.visible = visible }
        updateVisibilityTimer()
    }
    func setConversationVisible(_ visible: Bool) {
        conversationVisible = visible
        updateVisibilityTimer()
    }
    func setOrbVisible(_ visible: Bool) {
        orbVisible = visible
        updateVisibilityTimer()
    }
    private func updateVisibilityTimer() {
        timer?.invalidate(); timer = nil
        guard visible || orbVisible || conversationVisible else { return }
        timer = Timer.scheduledTimer(withTimeInterval: 0.25, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated { self?.driver.tick() }
        }
        timer?.tolerance = 0.05
    }
    private func startSpeechClock() {
        guard speechClock == nil else { return }
        speechClock = Timer.scheduledTimer(withTimeInterval: 1.0 / 30, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated { self?.stepSpeechClock() }
        }
    }
    func stepSpeechClock() {
        do { try realtimeAudio.drain() }
        catch { shell?.realtimeVoice?.session.playbackFailed() }
        guard speech.active || realtimeAudio.active else {
            // A short, monotonic settle after completion/cancellation. No mouth tail.
            voiceCues = VoiceCues(emphasis: voiceCues.emphasis * 0.65)
            if voiceCues.emphasis < 0.005 {
                voiceCues = VoiceCues(); speechClock?.invalidate(); speechClock = nil
            }
            return
        }
        observedPlayback.sample(); speech.tick()
        if speech.active { voiceCues = speech.cues }
    }
    func cancel() { shell?.handsFree = false; shell?.replies.presenter.clear(); shell?.cancelHubConversation(); shell?.realtimeVoice?.interrupt(); shell?.runtime.cancelOutput(); shell?.ptt.cancel(); stopRuntimeOutput() }
}

@MainActor
final class FacePanelController: NSObject, NSWindowDelegate {
    var onChange: (() -> Void)?
    let host: FaceHost
    let panel: NSPanel
    private let shell: ShellModel
    private var control: NativeButtonRegistration?
    private var elsewhere: AnyCancellable?
    var onOpenConversation: (() -> Void)?
    var onOpenSettings: (() -> Void)?
    var frame: CGRect { panel.frame }
    private var localEscape: Any?
    private var globalEscape: Any?
    private let persist: Bool
    struct Screens {
        var visible: [CGRect]
        var main: CGRect?
    }
    private let screens: @MainActor () -> Screens
    init(shell: ShellModel, screens: @escaping @MainActor () -> Screens = {
        Screens(visible: NSScreen.screens.map { $0.visibleFrame }, main: NSScreen.main?.visibleFrame)
    }) {
        self.shell = shell; self.screens = screens
        host = shell.faceHost; persist = !shell.testing
        panel = FacePanel(contentRect: NSRect(x: 0, y: 0, width: 120, height: 120),
                        styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
        super.init()
        panel.title = "Softmax Face"; panel.level = .floating
        panel.identifier = NSUserInterfaceItemIdentifier("softmax.face")
        panel.isReleasedWhenClosed = false; panel.isMovableByWindowBackground = true
        panel.isOpaque = false; panel.backgroundColor = .clear; panel.hasShadow = false
        panel.hidesOnDeactivate = false
        panel.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
        panel.delegate = self
        let button = OrbButton(frame: CGRect(x: 0, y: 0, width: 120, height: 120))
        button.title = ""; button.isBordered = false
        button.setAccessibilityLabel("Open conversation")
        button.onClick = { [weak self] in
            self?.onOpenConversation?()
        }
        button.onVoice = button.onClick
        button.contextMenu = { [weak self] in self?.contextMenu() }
        button.onDrop = { [weak self] in self?.clampToScreen(); self?.onChange?() }
        let artwork = BabybearCanvas(rootView: BabybearPresence(host: host, visible: true))
        // Drawing-only child: FacePanel, not SwiftUI's window-size negotiation,
        // owns the fixed native button bounds.
        artwork.sizingOptions = []
        artwork.frame = button.bounds
        artwork.autoresizingMask = [.width, .height]
        button.addSubview(artwork)
        panel.contentView = button
        // A hidden view leaves a clear panel, which lets clicks through.
        elsewhere = host.elsewhere.sink { [weak self] away in
            self?.panel.contentView?.isHidden = away
            self?.panel.ignoresMouseEvents = away
            self?.onChange?()
        }
        if !persist || !panel.setFrameUsingName("SoftmaxFace") {
            if let frame = NSScreen.main?.visibleFrame {
                panel.setFrameOrigin(CGPoint(x: frame.maxX - 300, y: frame.minY + 20))
            }
        }
        panel.setContentSize(NSSize(width: 120, height: 120))
        clampToScreen()
        SoftmaxWindowExclusionRegistry.shared.register(panel)
        // A removed or shrunken display must not strand the face until the next show().
        NotificationCenter.default.addObserver(self, selector: #selector(screenParametersChanged),
            name: NSApplication.didChangeScreenParametersNotification, object: nil)
    }
    func show() {
        clampToScreen(); host.setVisible(true); panel.orderFrontRegardless()
        if control?.isActive != true, let button = panel.contentView as? NSButton {
            do { control = try NativeButtonRegistration(button: button, registry: shell.appControls,
                id: "face.open_chat", window: "face", route: "face") }
            catch { shell.appControlFailure(.invalidRegistration) }
        }
        onChange?()
        watchEscape()
    }
    /// Watches while Babybear is on screen, drawn here or by the orb.
    private func watchEscape() {
        guard host.visible || shell.orbEnabled else {
            if let localEscape { NSEvent.removeMonitor(localEscape) }
            if let globalEscape { NSEvent.removeMonitor(globalEscape) }
            localEscape = nil; globalEscape = nil
            return
        }
        guard localEscape == nil else { return }
        let inputs: NSEvent.EventTypeMask = [.keyDown]
        localEscape = NSEvent.addLocalMonitorForEvents(matching: inputs) { [weak self] event in
            guard let self else { return event }
            guard event.type == .keyDown, event.keyCode == 53, !Self.isSynthetic(event) else {
                return event
            }
            return self.handleLocalEscape(keyWindow: NSApp.keyWindow) ? nil : event
        }
        // Uses only the existing monitor/grant; never requests keyboard permission.
        globalEscape = NSEvent.addGlobalMonitorForEvents(matching: inputs) { [weak self] event in
            let escape = event.type == .keyDown && event.keyCode == 53 && !Self.isSynthetic(event)
            Task { @MainActor in
                if escape { self?.handleGlobalEscape() }
            }
        }
    }
    /// An Escape that `macos.step` posted must not stop the turn that posted it.
    nonisolated static func isSynthetic(_ event: NSEvent) -> Bool {
        event.cgEvent?.getIntegerValueField(.eventSourceUserData) == InputInterlockState.syntheticTag
    }
    func handleGlobalEscape() {
        let mutingHandsFree = shell.handsFree
        shell.stopHandsFree()
        dismissOneLayer(mutingHandsFree: mutingHandsFree)
    }
    /// Returns true when Escape was meant for Babybear. Any other key window, such as
    /// Settings or the command palette, still receives it.
    func handleLocalEscape(keyWindow: NSWindow?) -> Bool {
        let mutingHandsFree = shell.handsFree
        shell.stopHandsFree()
        let addressed = keyWindow == nil || keyWindow is BabybearBubblePanel
        if addressed { dismissOneLayer(mutingHandsFree: mutingHandsFree) }
        else { stopCurrentTurn() }
        return addressed
    }
    private func dismissOneLayer(mutingHandsFree: Bool) {
        // Mute is synchronous, so route using the state from before capture stopped.
        if mutingHandsFree { host.cancel(); return }
        if onEscape?() == true { return }
        stopCurrentTurn()
    }
    private var turnRunning: Bool {
        shell.handsFree || shell.sendingText || host.hubConversation.turn != nil || host.speech.active
            || shell.realtimeVoice?.session.isTurnActive == true
            || [.listening, .thinking, .speaking].contains(shell.ptt.state)
    }
    private func stopCurrentTurn() {
        if turnRunning { host.cancel() }
    }
    /// Babybear is on screen from launch. The orb already draws it, and onboarding comes first.
    static func showsAtLaunch(testing: Bool, headless: Bool, state: AppState, orbEnabled: Bool) -> Bool {
        !testing && !headless && state != .onboarding && !orbEnabled
    }
    /// The orb and this panel both draw Babybear, so switching one swaps the other: never two, never none.
    /// Also runs at launch, when neither is up yet.
    func place(show: () -> Void) {
        if shell.orbEnabled {
            if host.visible { hide(stoppingTurn: false) }
        } else if Self.showsAtLaunch(testing: shell.testing, headless: shell.headlessRoomHost,
                                     state: shell.state, orbEnabled: false) { show() }
        watchEscape()
    }
    var watchesEscape: Bool { localEscape != nil }
    private func contextMenu() -> NSMenu {
        let menu = NSMenu()
        let settings = NSMenuItem(title: "Settings…", action: #selector(openSettingsItem), keyEquivalent: "")
        let hide = NSMenuItem(title: "Hide Babybear", action: #selector(hideItem), keyEquivalent: "")
        var items = [(settings, "face.menu.settings"), (hide, "face.menu.hide")]
        if shell.replies.presenter.canShowLast {
            let last = NSMenuItem(title: "Show last reply", action: #selector(showLastReplyItem), keyEquivalent: "")
            items.insert((last, "face.menu.last_reply"), at: 0)
        }
        for (item, id) in items {
            item.target = self
            SoftmaxStatusMenu.identify(item, as: id)
            menu.addItem(item)
        }
        let looks = shell.bears
        if looks.offered {
            menu.addItem(choiceMenu("Bear", id: "face.menu.bear", choices: looks.bearChoices,
                                    chosen: looks.bear, action: #selector(chooseBearItem(_:))))
            if looks.schemeApplies {
                menu.addItem(choiceMenu("Colors", id: "face.menu.bear_colors", choices: looks.schemeChoices,
                                        chosen: looks.scheme, action: #selector(chooseBearColorsItem(_:))))
            }
        }
        return menu
    }
    private func choiceMenu(_ title: String, id: String, choices: [BearChoice], chosen: String,
                            action: Selector) -> NSMenuItem {
        let parent = NSMenuItem(title: title, action: nil, keyEquivalent: "")
        SoftmaxStatusMenu.identify(parent, as: id)
        let submenu = NSMenu(title: title)
        for choice in choices {
            let item = NSMenuItem(title: choice.name, action: action, keyEquivalent: "")
            item.target = self; item.representedObject = choice.id
            item.state = choice.id == chosen ? .on : .off
            SoftmaxStatusMenu.identify(item, as: "\(id).\(choice.id)")
            submenu.addItem(item)
        }
        parent.submenu = submenu
        return parent
    }
    @objc private func chooseBearItem(_ item: NSMenuItem) {
        if let id = item.representedObject as? String { shell.bears.bear = id }
    }
    @objc private func chooseBearColorsItem(_ item: NSMenuItem) {
        if let id = item.representedObject as? String { shell.bears.scheme = id }
    }
    @objc private func showLastReplyItem() { shell.replies.presenter.showLast() }
    @objc private func openSettingsItem() { onOpenSettings?() }
    @objc private func hideItem() { hide() }
    var onEscape: (() -> Bool)?
    var onHide: (() -> Void)?
    func hide(stoppingTurn: Bool = true) {
        do { try control?.invalidate(); control = nil }
        catch { shell.appControlFailure(.exhausted) }
        onHide?()
        if stoppingTurn { host.cancel() }
        host.setVisible(false); panel.orderOut(nil)
        watchEscape()
        onChange?()
    }
    func windowDidMove(_ notification: Notification) {
        if persist { panel.saveFrame(usingName: "SoftmaxFace") }
        onChange?()
    }
    private func resize() {
        let size = host.compact ? NSSize(width: 80, height: 80) : NSSize(width: 120, height: 120)
        let top = panel.frame.maxY
        panel.setFrame(NSRect(x: panel.frame.minX, y: top - size.height, width: size.width, height: size.height), display: true)
        clampToScreen()
    }
    /// A face that is still wholly on a display stays put. Moving it never shows or hides it.
    @objc private func screenParametersChanged() {
        let before = panel.frame
        guard !screens().visible.contains(where: { $0.contains(before) }) else { return }
        clampToScreen()
        if panel.frame != before { onChange?() }
    }
    private func clampToScreen() {
        let screens = screens()
        guard let frame = screens.visible.first(where: { $0.intersects(panel.frame) }) ?? screens.main else { return }
        panel.setFrameOrigin(CGPoint(x: max(frame.minX, min(panel.frame.minX, frame.maxX - panel.frame.width)),
                                     y: max(frame.minY, min(panel.frame.minY, frame.maxY - panel.frame.height))))
    }
}

@MainActor
private final class FacePanel: NSPanel {
    override var canBecomeKey: Bool { false }
    override var canBecomeMain: Bool { false }
}

struct FacePanelView: View {
    @ObservedObject var host: FaceHost
    var hide: () -> Void
    var resize: () -> Void
    var model: ShellModel? = nil
    var openConversation: () -> Void = {}

    var body: some View {
        OptionalCogletButton("Open conversation", id: "face.open_chat", model: model,
            window: "face", route: "face", action: openConversation)
            .buttonStyle(BabybearButtonStyle(host: host))

    }
}

private struct BabybearButtonStyle: ButtonStyle {
    @ObservedObject var host: FaceHost
    func makeBody(configuration: Configuration) -> some View {
        BabybearPresence(host: host, visible: host.visible)
            .scaleEffect(configuration.isPressed ? 0.96 : 1)
            .contentShape(Circle())
    }
}
