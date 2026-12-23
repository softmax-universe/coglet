import AppKit
import SwiftUI
import SoftmaxCore

struct DomainUpdateCrownBubble: Equatable, Identifiable, Sendable {
    let id: String
    let domain: String
    let badge: HubPresenceBadge
    let domainTotalCount: Int
    let slotIndex: Int
    let overflowCount: Int?
    let arcYOffset: CGFloat

    var accessibilityLabel: String {
        "\(badge.label) update (\(domainTotalCount) unread), click to hear"
    }
}

enum DomainUpdateBubblesLayout {
    static let maxBubblesPerDomain = 3
    static let maxTotalBubbles = 5
    static let bubbleDiameter: CGFloat = 32
    static let bubbleSpacing: CGFloat = 8
    static let arcFlankDrop: CGFloat = 6
    static let maxBobAmplitude: CGFloat = 2
    static let glowAndShadowBleed: CGFloat = 14
    static let horizontalPadding: CGFloat = 18
    static let panelHeight: CGFloat = 76
    static let overheadGap: CGFloat = 0

    static func expand(_ updates: [HubPendingDomainUpdate]) -> [DomainUpdateCrownBubble] {
        let eligible = updates.filter { $0.count > 0 }
        guard !eligible.isEmpty else { return [] }
        let selected = Array(eligible.prefix(maxTotalBubbles))
        var allocations = Array(repeating: 1, count: selected.count)
        var remaining = maxTotalBubbles - selected.count
        for index in selected.indices where remaining > 0 {
            let cap = min(selected[index].count, maxBubblesPerDomain)
            let extra = min(max(0, cap - allocations[index]), remaining)
            allocations[index] += extra
            remaining -= extra
        }
        var raw: [(domain: String, badge: HubPresenceBadge, total: Int, slot: Int, overflow: Int?)] = []
        for (index, item) in selected.enumerated() {
            let slots = allocations[index]
            for slot in 0..<slots {
                let overflow = (slot == slots - 1 && item.count > slots) ? (item.count - slots) : nil
                raw.append((item.domain, item.badge, item.count, slot, overflow))
            }
        }
        let count = raw.count
        let mid = Double(count - 1) / 2.0
        return raw.enumerated().map { index, entry in
            let arcY: CGFloat
            if count >= 3 && mid > 0 {
                let norm = abs(Double(index) - mid) / mid
                arcY = CGFloat(norm * norm) * arcFlankDrop
            } else {
                arcY = 0
            }
            return DomainUpdateCrownBubble(
                id: "\(entry.domain)#\(entry.slot)",
                domain: entry.domain,
                badge: entry.badge,
                domainTotalCount: entry.total,
                slotIndex: entry.slot,
                overflowCount: entry.overflow,
                arcYOffset: arcY
            )
        }
    }

    static func panelSize(count: Int) -> CGSize {
        guard count > 0 else { return .zero }
        let width = CGFloat(count) * bubbleDiameter
            + CGFloat(max(0, count - 1)) * bubbleSpacing
            + horizontalPadding * 2
        return CGSize(width: width, height: panelHeight)
    }
}

/// Click-through first-mouse hosting view so a single click from an unfocused app triggers readout immediately.
final class FirstMouseHostingView<Content: View>: NSHostingView<Content> {
    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }
    override func makeTouchBar() -> NSTouchBar? { nil }
}

@MainActor
private final class DomainUpdateBubblesPanel: NSPanel {
    override var canBecomeKey: Bool { false }
    override var canBecomeMain: Bool { false }
}

@MainActor
final class DomainUpdateBubblesState: ObservableObject {
    @Published var bubbles: [DomainUpdateCrownBubble] = []
    @Published var isVisible = false
}

/// Dedicated auxiliary floating crown panel above Babybear (excluded from `SoftmaxApp.appWindows` and screen capture).
@MainActor
final class DomainUpdateBubblesOverlay {
    private let model: ShellModel
    private var panel: NSPanel?
    let state = DomainUpdateBubblesState()
    private var localReadoutEscape: Any?
    private var globalReadoutEscape: Any?
    private var readoutWatchTimer: Timer?

    init(model: ShellModel) {
        self.model = model
    }

    var isVisible: Bool { panel?.isVisible == true }
    var visibleFrame: CGRect? { panel?.isVisible == true ? panel?.frame : nil }
    var windowNumber: Int? { panel?.windowNumber }

    func sync(updates: [HubPendingDomainUpdate], anchor: CGRect?) {
        let expanded = DomainUpdateBubblesLayout.expand(updates)
        if state.bubbles != expanded { state.bubbles = expanded }
        syncReadoutEscapeMonitor()
        guard !expanded.isEmpty, (model.faceHost.visible || model.orbEnabled), let anchor else {
            if state.isVisible { state.isVisible = false }
            panel?.orderOut(nil)
            return
        }
        let target = ensurePanel()
        syncPanelAppearance(target)
        let size = DomainUpdateBubblesLayout.panelSize(count: expanded.count)
        let center = CGPoint(x: anchor.midX, y: anchor.midY)
        let screen = NSScreen.screens.first(where: { $0.frame.contains(center) }) ?? NSScreen.main
        if let visibleFrame = screen?.visibleFrame {
            let frame = OrbGeometry.overheadFrame(
                anchor: anchor,
                size: size,
                in: visibleFrame,
                gap: DomainUpdateBubblesLayout.overheadGap
            )
            if target.frame != frame { target.setFrame(frame, display: true) }
        }
        if !state.isVisible { state.isVisible = true }
        if !target.isVisible { target.orderFrontRegardless() }
    }

    func selectDomain(_ domain: String) {
        model.consumeDomainUpdates(domain: domain)
        syncReadoutEscapeMonitor()
    }

    @discardableResult
    func handleReadoutEscape() -> Bool {
        let host = model.faceHost
        guard model.orbEnabled, !host.visible,
              host.hubConversation.turn != nil || host.speech.active else {
            disarmReadoutEscapeMonitor()
            return false
        }
        host.cancel()
        disarmReadoutEscapeMonitor()
        return true
    }

    func shutdown() {
        disarmReadoutEscapeMonitor()
        state.isVisible = false
        state.bubbles = []
        if let panel {
            panel.orderOut(nil)
            SoftmaxWindowExclusionRegistry.shared.unregister(panel)
        }
        panel = nil
    }

    private func ensurePanel() -> NSPanel {
        if let panel { return panel }
        let created = DomainUpdateBubblesPanel(
            contentRect: CGRect(origin: .zero, size: DomainUpdateBubblesLayout.panelSize(count: 1)),
            styleMask: [.borderless, .nonactivatingPanel],
            backing: .buffered,
            defer: false
        )
        created.title = "Softmax Update Bubbles"
        created.identifier = NSUserInterfaceItemIdentifier("softmax.update_bubbles")
        created.level = .floating
        created.isOpaque = false
        created.backgroundColor = .clear
        created.hasShadow = false
        created.hidesOnDeactivate = false
        created.isReleasedWhenClosed = false
        created.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
        let hosting = FirstMouseHostingView(
            rootView: DomainUpdateBubblesView(state: state) { [weak self] domain in
                self?.selectDomain(domain)
            }
        )
        hosting.sizingOptions = []
        let content = NSView(frame: created.contentLayoutRect)
        hosting.frame = content.bounds
        hosting.autoresizingMask = [.width, .height]
        content.addSubview(hosting)
        created.contentView = content
        SoftmaxWindowExclusionRegistry.shared.register(created)
        panel = created
        return created
    }

    private func syncPanelAppearance(_ target: NSPanel) {
        switch UserDefaults.standard.string(forKey: "appearance") {
        case "Dark": target.appearance = NSAppearance(named: .darkAqua)
        case "Light": target.appearance = NSAppearance(named: .aqua)
        default: target.appearance = nil
        }
    }

    private func syncReadoutEscapeMonitor() {
        let host = model.faceHost
        let needsMonitor = model.orbEnabled && !host.visible && (host.hubConversation.turn != nil || host.speech.active)
        guard needsMonitor else {
            disarmReadoutEscapeMonitor()
            return
        }
        if localReadoutEscape == nil {
            localReadoutEscape = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] event in
                guard event.keyCode == 53, let self else { return event }
                if NSApp.keyWindow != nil {
                    _ = self.handleReadoutEscape()
                    return event
                }
                return self.handleReadoutEscape() ? nil : event
            }
        }
        if globalReadoutEscape == nil {
            globalReadoutEscape = NSEvent.addGlobalMonitorForEvents(matching: .keyDown) { [weak self] event in
                if event.keyCode == 53 {
                    Task { @MainActor in _ = self?.handleReadoutEscape() }
                }
            }
        }
        if readoutWatchTimer == nil {
            let timer = Timer(timeInterval: 0.25, repeats: true) { [weak self] timer in
                let shouldStop = MainActor.assumeIsolated { () -> Bool in
                    guard let self else { return true }
                    let host = self.model.faceHost
                    if !self.model.orbEnabled || host.visible || (host.hubConversation.turn == nil && !host.speech.active) {
                        self.disarmReadoutEscapeMonitor()
                    }
                    return false
                }
                if shouldStop { timer.invalidate() }
            }
            readoutWatchTimer = timer
            RunLoop.main.add(timer, forMode: .common)
        }
    }

    private func disarmReadoutEscapeMonitor() {
        if let localReadoutEscape { NSEvent.removeMonitor(localReadoutEscape) }
        if let globalReadoutEscape { NSEvent.removeMonitor(globalReadoutEscape) }
        localReadoutEscape = nil
        globalReadoutEscape = nil
        readoutWatchTimer?.invalidate()
        readoutWatchTimer = nil
    }
}

struct DomainUpdateBubblesView: View {
    @ObservedObject var state: DomainUpdateBubblesState
    let onSelectDomain: (String) -> Void
    @AppStorage("appearance") private var appearance = "System"
    @Environment(\.colorScheme) private var systemScheme
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.softmaxFreezeMotion) private var freezeMotion

    private var effectiveDark: Bool {
        switch appearance {
        case "Dark": return true
        case "Light": return false
        default: return systemScheme == .dark
        }
    }

    var body: some View {
        let animated = state.isVisible && !reduceMotion && !freezeMotion
        TimelineView(.animation(minimumInterval: 1.0 / 24.0, paused: !animated)) { timeline in
            let phaseBase = animated ? timeline.date.timeIntervalSinceReferenceDate * 2.2 : 0
            HStack(spacing: DomainUpdateBubblesLayout.bubbleSpacing) {
                ForEach(Array(state.bubbles.enumerated()), id: \.element.id) { index, bubble in
                    let bob = animated ? CGFloat(sin(phaseBase + Double(index) * 0.95)) * DomainUpdateBubblesLayout.maxBobAmplitude : 0
                    DomainUpdateBubbleButton(
                        bubble: bubble,
                        isDark: effectiveDark,
                        action: { onSelectDomain(bubble.domain) }
                    )
                    .offset(y: bubble.arcYOffset + bob)
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .center)
        }
        .background(Color.clear)
    }
}

private struct DomainUpdateBubbleButton: View {
    let bubble: DomainUpdateCrownBubble
    let isDark: Bool
    let action: () -> Void

    private static let symbolInk = Color(red: 0.14, green: 0.08, blue: 0.02)
    private static let coreCenter = Color(red: 1.0, green: 0.91, blue: 0.52)
    private static let coreEdge = Color(red: 0.96, green: 0.62, blue: 0.13)

    var body: some View {
        Button(action: action) {
            ZStack {
                Circle()
                    .fill(
                        RadialGradient(
                            colors: [
                                Color(red: 1.0, green: 0.78, blue: 0.24).opacity(isDark ? 0.46 : 0.34),
                                Color(red: 1.0, green: 0.68, blue: 0.12).opacity(0.0)
                            ],
                            center: .center,
                            startRadius: 10,
                            endRadius: 22
                        )
                    )
                    .frame(width: 42, height: 42)
                Circle()
                    .fill(
                        RadialGradient(
                            colors: [Self.coreCenter, Self.coreEdge],
                            center: UnitPoint(x: 0.38, y: 0.32),
                            startRadius: 2,
                            endRadius: 18
                        )
                    )
                    .frame(
                        width: DomainUpdateBubblesLayout.bubbleDiameter,
                        height: DomainUpdateBubblesLayout.bubbleDiameter
                    )
                    .overlay(
                        Circle().strokeBorder(
                            isDark
                                ? Color.white.opacity(0.88)
                                : Color(red: 0.48, green: 0.26, blue: 0.02).opacity(0.88),
                            lineWidth: 1.5
                        )
                    )
                    .shadow(
                        color: isDark
                            ? Color(red: 1.0, green: 0.73, blue: 0.18).opacity(0.65)
                            : Color(red: 0.72, green: 0.40, blue: 0.04).opacity(0.42),
                        radius: 5,
                        x: 0,
                        y: isDark ? 0 : 1.5
                    )
                Text(bubble.badge.symbol)
                    .font(.system(size: bubble.badge.symbol.count > 1 ? 12 : 15, weight: .heavy, design: .rounded))
                    .foregroundStyle(Self.symbolInk)
            }
            .frame(
                width: DomainUpdateBubblesLayout.bubbleDiameter,
                height: DomainUpdateBubblesLayout.bubbleDiameter
            )
            .overlay(alignment: .topTrailing) {
                if let overflow = bubble.overflowCount {
                    Text("+\(overflow)")
                        .font(.system(size: 9.5, weight: .bold, design: .rounded))
                        .foregroundStyle(Color.white)
                        .padding(.horizontal, 4.5)
                        .padding(.vertical, 1.5)
                        .background(
                            Capsule(style: .continuous)
                                .fill(Color(red: 0.16, green: 0.10, blue: 0.03))
                        )
                        .overlay(
                            Capsule(style: .continuous)
                                .strokeBorder(Self.coreCenter, lineWidth: 1)
                        )
                        .offset(x: 6, y: -5)
                }
            }
            .contentShape(Circle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(bubble.accessibilityLabel)
        .accessibilityIdentifier("update_bubble.\(bubble.domain).\(bubble.slotIndex)")
    }
}
