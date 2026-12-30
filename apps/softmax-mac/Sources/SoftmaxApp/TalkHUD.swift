import AppKit
import SwiftUI
import SoftmaxCore

enum HUDPresentation: String, CaseIterable {
    case idle, listening, thinking, speaking, cancelled, microphoneDenied = "microphone-denied", offline, error
    /// Press-again mode ignores the key's release: the next press sends.
    func title(for mode: TalkMode) -> String {
        switch self {
        case .idle: mode == .toggle ? "Press to talk" : "Hold to talk"
        case .listening: mode == .toggle ? "Listening · press again to send" : "Listening · release to send"
        case .thinking: "Thinking"
        case .speaking: "Speaking · Esc to stop"
        case .cancelled: "Cancelled · nothing sent"
        case .microphoneDenied: "Microphone access is off"
        case .offline: "Hub disconnected"
        case .error: "Audio stopped · check Settings"
        }
    }
    func hint(for mode: TalkMode) -> String {
        switch self {
        case .idle: ""
        case .listening: mode == .toggle ? "Press the talk key again to send" : "Release to send"
        case .thinking: "Esc to cancel"
        case .speaking: "Esc to stop"
        case .cancelled: "Audio discarded"
        case .microphoneDenied: "Open Settings → Permissions"
        case .offline: "Review connection in Settings"
        case .error: "Review audio in Settings"
        }
    }
    /// What VoiceOver hears: the panel's title, naming the recorded key where one is needed.
    func announcement(for mode: TalkMode, hotkey: String) -> String {
        switch self {
        case .idle: mode == .toggle ? "Press \(hotkey) to talk" : "Hold \(hotkey) to talk"
        case .listening: mode == .toggle ? "Listening. Press \(hotkey) again to send" : "Listening. Release \(hotkey) to send"
        default: title(for: mode)
        }
    }
}

@MainActor final class TalkHUD {
    var onChange: (() -> Void)?
    var announce: (String) -> Void = { text in
        NSAccessibility.post(element: NSApp as Any, notification: .announcementRequested,
            userInfo: [.announcement: text, .priority: NSAccessibilityPriorityLevel.medium.rawValue])
    }
    private var panel: NSPanel?
    private var last: AppState = .idle
    private var hideTask: Task<Void, Never>?
    private var cancelledUntil = 0.0
    let presentation = HUDModel()
    var surfaceVisible: Bool { panel?.isVisible == true }
    var surfaceState: String { presentation.state.rawValue }
    var surfaceElapsed: TimeInterval { presentation.elapsed }
    var surfaceLevel: Float { presentation.level }
    func update(model: ShellModel, faceVisible: Bool = false) {
        // Before any early return, so the passive presentation never keeps an old mode or key.
        let mode: TalkMode = model.toggleMode ? .toggle : .hold
        let copyChanged = presentation.mode != mode || presentation.hotkey != model.hotkeyName
        presentation.mode = mode; presentation.hotkey = model.hotkeyName
        if faceVisible || model.faceHost.elsewhere.value {
            // Retire any previous cancellation timer/panel as soon as Babybear
            // takes over, and keep passive snapshots current without a window.
            hideTask?.cancel(); hideTask = nil; cancelledUntil = 0
            last = model.talkState
            presentation.state = HUDPresentation(rawValue: model.talkState.rawValue) ?? .idle
            presentation.level = model.level; presentation.elapsed = model.elapsed
            panel?.orderOut(nil)
            onChange?()
            return
        }
        let state: HUDPresentation
        switch model.talkState {
        case .listening: state = .listening
        case .thinking: state = .thinking
        case .speaking: state = .speaking
        case .error: state = .error
        case .offline: state = .offline
        default:
            if last == .listening { state = .cancelled }
            else {
                if ProcessInfo.processInfo.systemUptime < cancelledUntil { return }
                panel?.orderOut(nil); last = model.talkState; onChange?(); return
            }
        }
        let changed = last != model.talkState
        last = model.talkState
        hideTask?.cancel()
        if panel == nil {
            let panel = NSPanel(contentRect: NSRect(x: 0, y: 0, width: 320, height: 88),
                styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
            panel.level = .statusBar; panel.hidesOnDeactivate = false
            panel.identifier = NSUserInterfaceItemIdentifier("softmax.hud")
            panel.isReleasedWhenClosed = false; panel.ignoresMouseEvents = true
            panel.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
            panel.contentView = NSHostingView(rootView: SoftmaxWindowRoot { LiveTalkHUDView(model: presentation) })
            SoftmaxWindowExclusionRegistry.shared.register(panel)
            self.panel = panel
        }
        presentation.state = state; presentation.level = model.level
        presentation.elapsed = model.elapsed
        let scale = max(1, UserDefaults.standard.double(forKey: "textScale"))
        panel?.setContentSize(NSSize(width: 320, height: ceil(88 * scale)))
        if let screen = NSScreen.main ?? NSScreen.screens.first {
            let area = screen.visibleFrame
            panel?.setFrameOrigin(NSPoint(x: area.maxX - 344, y: area.maxY - ceil(88 * scale) - 16))
        }
        if changed, let panel, !panel.isVisible, !NSWorkspace.shared.accessibilityDisplayShouldReduceMotion {
            panel.alphaValue = 0; panel.orderFrontRegardless()
            NSAnimationContext.runAnimationGroup { context in
                context.duration = Double(SoftmaxDesignTokens.motionHudFadeMs) / 1000
                panel.animator().alphaValue = 1
            }
        } else { panel?.alphaValue = 1; panel?.orderFrontRegardless() }
        if state == .cancelled {
            cancelledUntil = ProcessInfo.processInfo.systemUptime + 1.5
            hideTask = Task { [weak self] in
                try? await Task.sleep(for: .seconds(1.5))
                guard !Task.isCancelled else { return }
                self?.panel?.orderOut(nil)
                self?.onChange?()
            }
        }
        // A new mode or key changes the instruction while still listening; level ticks don't.
        if changed || (copyChanged && state == .listening) {
            announce(state.announcement(for: presentation.mode, hotkey: presentation.hotkey))
        }
    }
}

@MainActor final class HUDModel: ObservableObject {
    @Published var state: HUDPresentation = .idle
    @Published var level: Float = 0
    @Published var elapsed: TimeInterval = 0
    @Published var hotkey = "Right Option"
    @Published var mode: TalkMode = .hold
}
private struct LiveTalkHUDView: View {
    @ObservedObject var model: HUDModel
    var body: some View { TalkHUDView(state: model.state, level: model.level, elapsed: model.elapsed, hotkey: model.hotkey, mode: model.mode) }
}

struct TalkHUDView: View {
    var state: HUDPresentation
    var level: Float
    var elapsed: TimeInterval
    var hotkey: String
    var mode: TalkMode = .hold
    /// Native geometry tests read where the title and timer were actually laid out.
    var frameChanged: ((String, CGRect) -> Void)?
    @Environment(\.softmaxTextScale) private var scale
    var body: some View {
        content.frame(height: ceil(88 * scale)).coordinateSpace(name: "talkHUD")
            .modifier(SoftmaxTheme()).clipShape(RoundedRectangle(cornerRadius: SoftmaxDesignTokens.radiusWindow))
    }
    /// Without the panel's fixed height, so tests can measure what the text needs.
    var content: some View {
        VStack(alignment: .leading, spacing: SoftmaxDesignTokens.spacing[1]) {
            HStack {
                Text(state.title(for: mode)).fontWeight(.semibold).fixedSize(horizontal: false, vertical: true)
                    .background(measure("title"))
                Spacer(minLength: 4)
                if state == .listening {
                    Text(String(format: "%02d:%02d", Int(elapsed) / 60, Int(elapsed) % 60)).monospacedDigit()
                        .background(measure("timer"))
                }
            }
            if state == .listening {
                ProgressView(value: Double(min(1, max(0, level))), total: 1).accessibilityLabel("Microphone level")
            } else { Text(state == .idle ? hotkey : state.hint(for: mode)).softmaxFont(SoftmaxDesignTokens.fontCaption) }
        }.padding(SoftmaxDesignTokens.spacing[3]).frame(width: 320)
    }
    private func measure(_ id: String) -> some View {
        GeometryReader { proxy in
            Color.clear.onAppear { frameChanged?(id, proxy.frame(in: .named("talkHUD"))) }
                .onChange(of: proxy.frame(in: .named("talkHUD"))) { _, frame in frameChanged?(id, frame) }
        }
    }
}
