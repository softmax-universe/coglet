import AppKit
import SwiftUI
import SoftmaxCore

enum HUDPresentation: String, CaseIterable {
    case idle, listening, thinking, speaking, cancelled, microphoneDenied = "microphone-denied", offline, error
    var title: String {
        switch self {
        case .idle: "Ready to talk"
        case .listening: "Listening"
        case .thinking: "Thinking"
        case .speaking: "Speaking · Esc to stop"
        case .cancelled: "Cancelled · nothing sent"
        case .microphoneDenied: "Microphone access is off"
        case .offline: "Hub disconnected"
        case .error: "Audio stopped · check Settings"
        }
    }
    var hint: String {
        switch self {
        case .idle: ""
        case .listening: ""
        case .thinking: "Esc to cancel"
        case .speaking: "Esc to stop"
        case .cancelled: "Audio discarded"
        case .microphoneDenied: "Open Settings → Permissions"
        case .offline: "Review connection in Settings"
        case .error: "Review audio in Settings"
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
        let copyChanged = presentation.toggleMode != model.toggleMode || presentation.hotkey != model.hotkeyName
        presentation.toggleMode = model.toggleMode
        presentation.hotkey = model.hotkeyName
        if faceVisible {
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
        presentation.elapsed = model.elapsed; presentation.hotkey = model.hotkeyName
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
        if changed || (copyChanged && state == .listening) { announce(presentation.announcement) }
    }
}

@MainActor final class HUDModel: ObservableObject {
    @Published var state: HUDPresentation = .idle
    @Published var level: Float = 0
    @Published var elapsed: TimeInterval = 0
    @Published var hotkey = "Right Option"
    @Published var toggleMode = false
    var announcement: String { state.announcement(toggleMode: toggleMode, hotkey: hotkey) }
}
private struct LiveTalkHUDView: View {
    @ObservedObject var model: HUDModel
    var body: some View {
        TalkHUDView(state: model.state, level: model.level, elapsed: model.elapsed, hotkey: model.hotkey,
            toggleMode: model.toggleMode)
    }
}

struct TalkHUDView: View {
    var state: HUDPresentation
    var level: Float
    var elapsed: TimeInterval
    var hotkey: String
    var toggleMode = false
    // Native geometry tests observe the actual laid-out text, not estimates.
    var frameChanged: ((String, CGRect) -> Void)? = nil
    @Environment(\.softmaxTextScale) private var scale
    var body: some View {
        VStack(alignment: .leading, spacing: SoftmaxDesignTokens.spacing[1]) {
            HStack {
                Text(state.title).fontWeight(.semibold).fixedSize(horizontal: false, vertical: true)
                    .background(measure("title"))
                Spacer(minLength: 4)
                if state == .listening {
                    Text(String(format: "%02d:%02d", Int(elapsed) / 60, Int(elapsed) % 60)).monospacedDigit()
                        .fixedSize().background(measure("timer"))
                }
            }
            if state == .idle || state == .listening {
                Text(state.instruction(toggleMode: toggleMode, hotkey: hotkey))
                    .softmaxFont(SoftmaxDesignTokens.fontCaption)
                    .fixedSize(horizontal: false, vertical: true).background(measure("instruction"))
            }
            if state == .listening {
                ProgressView(value: Double(min(1, max(0, level))), total: 1).accessibilityLabel("Microphone level")
            } else if state != .idle { Text(state.hint).softmaxFont(SoftmaxDesignTokens.fontCaption) }
        }.padding(SoftmaxDesignTokens.spacing[3]).frame(width: 320, height: ceil(88 * scale))
            .coordinateSpace(name: "talkHUD")
            .modifier(SoftmaxTheme()).clipShape(RoundedRectangle(cornerRadius: SoftmaxDesignTokens.radiusWindow))
    }
}

private extension TalkHUDView {
    func measure(_ id: String) -> some View {
        GeometryReader { proxy in
            Color.clear.onAppear { frameChanged?(id, proxy.frame(in: .named("talkHUD"))) }
                .onChange(of: proxy.frame(in: .named("talkHUD"))) { _, frame in frameChanged?(id, frame) }
        }
    }
}

extension HUDPresentation {
    func instruction(toggleMode: Bool, hotkey: String) -> String {
        switch self {
        case .idle: toggleMode ? "Press \(hotkey) to talk" : "Hold \(hotkey) to talk"
        case .listening: toggleMode ? "Press \(hotkey) again to send" : "Release \(hotkey) to send"
        default: hint
        }
    }
    func announcement(toggleMode: Bool, hotkey: String) -> String {
        // Other titles already say what there is to do.
        guard self == .idle || self == .listening else { return title }
        return "\(title). \(instruction(toggleMode: toggleMode, hotkey: hotkey))"
    }
}
