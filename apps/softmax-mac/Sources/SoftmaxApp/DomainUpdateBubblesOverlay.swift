import AppKit
import QuartzCore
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
        "\(badge.label) update (\(domainTotalCount) unread), click to open"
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
    /// Bubbles tuck toward the icons; both rows carry transparent glow padding.
    static let rowOverlap: CGFloat = 18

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

    static func panelSize(icons: [CompanionAppIcon], bubbleCount count: Int) -> CGSize {
        let iconWidth = CompanionIconLayout.rowWidth(icons)
        guard count > 0 else { return CGSize(width: iconWidth, height: CompanionIconLayout.rowHeight) }
        let width = CGFloat(count) * bubbleDiameter
            + CGFloat(max(0, count - 1)) * bubbleSpacing
            + horizontalPadding * 2
        return CGSize(width: max(width, iconWidth),
                      height: CompanionIconLayout.rowHeight + panelHeight - rowOverlap)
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
    @Published var icons: [CompanionAppIcon] = []
    /// Native app icons by `CompanionAppIcon.id`; missing entries draw a fallback tile.
    @Published var images: [String: NSImage] = [:]
    /// Bubbles for the expanded app only; empty while collapsed.
    @Published var bubbles: [DomainUpdateCrownBubble] = []
    @Published var expandedID: String?
    /// No room above the head: rows are mirrored so icons stay nearest to it.
    @Published var isBelowHead = false
}

/// Icons for the apps the cogent is using; clicking one brings its app forward.
/// Floating app icons above Babybear, foreground app largest and in front. A dot marks unread
/// updates; clicking that icon expands them as bubbles, and clicking a bubble opens them as a reply.
/// The panel is excluded from `SoftmaxApp.appWindows` and screen capture.
@MainActor
final class DomainUpdateBubblesOverlay {
    private let model: ShellModel
    private var panel: NSPanel?
    private var floatingView: NSView?
    private var reduceMotionObserver: NSObjectProtocol?
    private var lastInput: (apps: CompanionAppContext, updates: [HubPendingDomainUpdate], anchor: CGRect?)?
    private var imagePIDs: [String: Int32] = [:]
    /// Expanding or collapsing changes the space the chat bubble must clear.
    var onLayoutChange: (() -> Void)?
    var bringToFront: @MainActor (RunningCompanionApp) -> Void = DomainUpdateBubblesOverlay.activate
    let state = DomainUpdateBubblesState()
    private var localReadoutEscape: Any?
    private var globalReadoutEscape: Any?
    private var readoutWatchTimer: Timer?

    init(model: ShellModel) {
        self.model = model
        reduceMotionObserver = NSWorkspace.shared.notificationCenter.addObserver(
            forName: NSWorkspace.accessibilityDisplayOptionsDidChangeNotification, object: nil, queue: .main
        ) { [weak self] _ in
            Task { @MainActor in self?.syncFloatAnimation() }
        }
    }

    var isVisible: Bool { panel?.isVisible == true }
    var visibleFrame: CGRect? { panel?.isVisible == true ? panel?.frame : nil }
    var windowNumber: Int? { panel?.windowNumber }
    var isFloating: Bool { floatingView?.layer?.animation(forKey: Self.floatKey) != nil }

    /// The idle bob runs in the window server. Redrawing the rows from SwiftUI on every tick
    /// instead costs the app constant layout work for as long as Babybear is on screen.
    private static let floatKey = "softmax.float"
    private static func floatAnimation() -> CABasicAnimation {
        let bob = CABasicAnimation(keyPath: "transform.translation.y")
        bob.fromValue = -DomainUpdateBubblesLayout.maxBobAmplitude
        bob.toValue = DomainUpdateBubblesLayout.maxBobAmplitude
        bob.duration = 1.8
        bob.autoreverses = true
        bob.repeatCount = .infinity
        bob.timingFunction = CAMediaTimingFunction(name: .easeInEaseOut)
        bob.preferredFrameRateRange = CAFrameRateRange(minimum: 8, maximum: 30, preferred: 24)
        bob.isRemovedOnCompletion = false
        return bob
    }

    private func syncFloatAnimation() {
        guard isVisible, !NSWorkspace.shared.accessibilityDisplayShouldReduceMotion else {
            floatingView?.layer?.removeAnimation(forKey: Self.floatKey)
            return
        }
        if !isFloating { floatingView?.layer?.add(Self.floatAnimation(), forKey: Self.floatKey) }
    }

    func sync(apps: CompanionAppContext, updates: [HubPendingDomainUpdate], anchor: CGRect?) {
        lastInput = (apps, updates, anchor)
        let icons = CompanionApps.icons(context: apps, pending: updates)
        syncImages(icons)
        if state.icons != icons { state.icons = icons }
        syncReadoutEscapeMonitor()
        let shown = !icons.isEmpty && (model.faceHost.visible || model.orbEnabled) && anchor != nil
        let expandedUpdate = shown ? icons.first { $0.id == state.expandedID }?.pending : nil
        if expandedUpdate == nil, state.expandedID != nil { state.expandedID = nil }
        let bubbles = DomainUpdateBubblesLayout.expand(expandedUpdate.map { [$0] } ?? [])
        if state.bubbles != bubbles { state.bubbles = bubbles }
        guard shown, let anchor else {
            panel?.orderOut(nil)
            syncFloatAnimation()
            return
        }
        let target = ensurePanel()
        syncPanelAppearance(target)
        let size = DomainUpdateBubblesLayout.panelSize(icons: icons, bubbleCount: bubbles.count)
        let center = CGPoint(x: anchor.midX, y: anchor.midY)
        let screen = NSScreen.screens.first(where: { $0.frame.contains(center) }) ?? NSScreen.main
        if let visibleFrame = screen?.visibleFrame {
            let frame = OrbGeometry.overheadFrame(
                anchor: anchor,
                size: size,
                in: visibleFrame,
                gap: DomainUpdateBubblesLayout.overheadGap
            )
            let below = frame.midY < anchor.midY
            if state.isBelowHead != below { state.isBelowHead = below }
            if target.frame != frame { target.setFrame(frame, display: true) }
        }
        if !target.isVisible { target.orderFrontRegardless() }
        syncFloatAnimation()
    }

    /// Brings the app forward, and expands or collapses its unread updates. Icons without any
    /// only collapse.
    func selectIcon(_ id: String) {
        if let app = state.icons.first(where: { $0.id == id })?.app { bringToFront(app) }
        let hasUnread = state.icons.contains { $0.id == id && $0.unread > 0 }
        state.expandedID = hasUnread && state.expandedID != id ? id : nil
        resync()
    }

    /// macOS may ignore `activate` from an app that is not active itself, as here. Opening the
    /// running app through Launch Services works and restores a minimized window. A bare Java
    /// process has no bundle to open.
    private static func activate(_ app: RunningCompanionApp) {
        guard let running = NSRunningApplication(processIdentifier: app.pid), !running.isTerminated else { return }
        guard let url = running.bundleURL, url.pathExtension.lowercased() == "app" else {
            running.activate(options: .activateAllWindows)
            return
        }
        let configuration = NSWorkspace.OpenConfiguration()
        configuration.activates = true
        NSWorkspace.shared.openApplication(at: url, configuration: configuration)
    }

    func selectDomain(_ domain: String) {
        state.expandedID = nil
        model.consumeDomainUpdates(domain: domain)
        resync()
    }

    private func resync() {
        guard let lastInput else { return }
        sync(apps: lastInput.apps, updates: lastInput.updates, anchor: lastInput.anchor)
        onLayoutChange?()
    }

    /// Icon lookup is not free, so it runs once per app process rather than per frame.
    private func syncImages(_ icons: [CompanionAppIcon]) {
        var pids: [String: Int32] = [:]
        var images: [String: NSImage] = [:]
        for icon in icons {
            // A Java client's own icon is the generic Java one; draw the fallback tile instead.
            guard icon.id != CompanionApps.computerID, let app = icon.app, !app.bundleID.hasPrefix("java:") else { continue }
            if imagePIDs[icon.id] == app.pid, let cached = state.images[icon.id] {
                images[icon.id] = cached
            } else {
                images[icon.id] = NSRunningApplication(processIdentifier: app.pid)?.icon
            }
            pids[icon.id] = app.pid
        }
        imagePIDs = pids
        if state.images != images { state.images = images }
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
        state.icons = []; state.images = [:]; state.bubbles = []; state.expandedID = nil
        lastInput = nil; imagePIDs = [:]
        if let panel {
            panel.orderOut(nil)
            SoftmaxWindowExclusionRegistry.shared.unregister(panel)
        }
        panel = nil
        floatingView = nil
        if let reduceMotionObserver { NSWorkspace.shared.notificationCenter.removeObserver(reduceMotionObserver) }
        reduceMotionObserver = nil
    }

    private func ensurePanel() -> NSPanel {
        if let panel { return panel }
        let created = DomainUpdateBubblesPanel(
            contentRect: CGRect(x: 0, y: 0, width: 52, height: CompanionIconLayout.rowHeight),
            styleMask: [.borderless, .nonactivatingPanel],
            backing: .buffered,
            defer: false
        )
        created.title = "Softmax App Icons"
        created.identifier = NSUserInterfaceItemIdentifier("softmax.update_bubbles")
        created.level = .floating
        created.isOpaque = false
        created.backgroundColor = .clear
        created.hasShadow = false
        created.hidesOnDeactivate = false
        created.isReleasedWhenClosed = false
        created.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
        let hosting = FirstMouseHostingView(
            rootView: DomainUpdateBubblesView(
                state: state,
                onSelectIcon: { [weak self] in self?.selectIcon($0) },
                onSelectDomain: { [weak self] in self?.selectDomain($0) })
        )
        hosting.sizingOptions = []
        hosting.wantsLayer = true
        floatingView = hosting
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
    let onSelectIcon: (String) -> Void
    let onSelectDomain: (String) -> Void
    @AppStorage("appearance") private var appearance = "System"
    @Environment(\.colorScheme) private var systemScheme

    private var effectiveDark: Bool {
        switch appearance {
        case "Dark": return true
        case "Light": return false
        default: return systemScheme == .dark
        }
    }

    var body: some View {
        VStack(spacing: -DomainUpdateBubblesLayout.rowOverlap) {
            if state.isBelowHead {
                iconRow
                if !state.bubbles.isEmpty { bubbleRow }
            } else {
                if !state.bubbles.isEmpty { bubbleRow }
                iconRow
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: state.isBelowHead ? .top : .bottom)
        .background(Color.clear)
    }

    private var iconRow: some View {
        let slots = CompanionIconLayout.slots(state.icons)
        return ZStack {
            ForEach(Array(zip(state.icons, slots).enumerated()), id: \.element.0.id) { index, item in
                let (icon, slot) = item
                CompanionAppIconButton(icon: icon, image: state.images[icon.id], diameter: slot.diameter,
                                       isExpanded: state.expandedID == icon.id, isDark: effectiveDark,
                                       action: { onSelectIcon(icon.id) })
                    // SwiftUI's y grows downward from the row's middle.
                    .offset(x: slot.center.x, y: CompanionIconLayout.rowHeight / 2 - slot.center.y)
                    .zIndex(icon.isForeground ? 100 : Double(-index))
            }
        }
        .frame(width: CompanionIconLayout.rowWidth(state.icons), height: CompanionIconLayout.rowHeight)
        .zIndex(1)
    }

    private var bubbleRow: some View {
        HStack(spacing: DomainUpdateBubblesLayout.bubbleSpacing) {
            ForEach(state.bubbles) { bubble in
                DomainUpdateBubbleButton(
                    bubble: bubble,
                    isDark: effectiveDark,
                    action: { onSelectDomain(bubble.domain) }
                )
                .offset(y: bubble.arcYOffset)
            }
        }
        .frame(height: DomainUpdateBubblesLayout.panelHeight)
    }
}

/// One floating app icon with a notification dot while it has unread updates.
private struct CompanionAppIconButton: View {
    let icon: CompanionAppIcon
    let image: NSImage?
    let diameter: CGFloat
    let isExpanded: Bool
    let isDark: Bool
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            artwork
                .frame(width: diameter, height: diameter)
                .shadow(color: .black.opacity(isDark ? 0.5 : 0.28), radius: 2.5, x: 0, y: 1.5)
                .overlay(alignment: .topTrailing) {
                    if icon.unread > 0 {
                        let dot = max(9, diameter * 0.3)
                        Circle().fill(Color(red: 1.0, green: 0.23, blue: 0.19))
                            .overlay(Circle().strokeBorder(.white, lineWidth: 1.5))
                            .frame(width: dot, height: dot)
                            .offset(x: dot * 0.25, y: -dot * 0.25)
                    }
                }
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .help(icon.label)
        .accessibilityLabel(accessibilityLabel)
        .accessibilityIdentifier("app_icon.\(icon.id)")
    }

    private var accessibilityLabel: String {
        let name = icon.isForeground ? "\(icon.label), in front" : icon.label
        guard icon.unread > 0 else { return "\(name), click to open" }
        return "\(name), \(icon.unread) unread, click to open and \(isExpanded ? "hide" : "show") them"
    }

    @ViewBuilder private var artwork: some View {
        if let image {
            Image(nsImage: image).resizable().interpolation(.high).scaledToFit()
        } else if icon.id == CompanionApps.minecraftDomain {
            BlockTile()
        } else if icon.id == CompanionApps.computerID {
            tile.overlay(Image(systemName: "desktopcomputer")
                .font(.system(size: diameter * 0.46, weight: .semibold))
                .foregroundStyle(.white))
        } else {
            tile.overlay(Text(icon.symbol)
                .font(.system(size: diameter * (icon.symbol.count > 1 ? 0.4 : 0.52), weight: .heavy, design: .rounded))
                .foregroundStyle(.white))
        }
    }

    private var tile: some View {
        RoundedRectangle(cornerRadius: diameter * 0.24, style: .continuous)
            .fill(LinearGradient(colors: [Color(red: 0.45, green: 0.42, blue: 0.92), Color(red: 0.31, green: 0.25, blue: 0.75)],
                                 startPoint: .top, endPoint: .bottom))
            .padding(diameter * 0.06)
    }
}

/// Original pixel-block tile for the game, whose Java process has no icon of its own.
private struct BlockTile: View {
    /// g/G grass, d/D/s soil.
    private static let rows = ["gGggGggG", "GggGggGg", "gGdgGgdG", "dgDdgdDd", "dDdsdDdd", "DddDddsd", "dsdddDdD", "ddDdsddd"]
    private static let colors: [Character: Color] = [
        "g": Color(red: 0.44, green: 0.74, blue: 0.30), "G": Color(red: 0.36, green: 0.64, blue: 0.24),
        "d": Color(red: 0.55, green: 0.38, blue: 0.25), "D": Color(red: 0.46, green: 0.31, blue: 0.20),
        "s": Color(red: 0.64, green: 0.47, blue: 0.33)
    ]
    var body: some View {
        GeometryReader { proxy in
            let inset = proxy.size.width * 0.06
            Canvas(rendersAsynchronously: false) { context, size in
                let cell = size.width / CGFloat(Self.rows.count)
                for (y, row) in Self.rows.enumerated() {
                    for (x, key) in row.enumerated() {
                        // Overdraw slightly so antialiasing leaves no seams.
                        context.fill(Path(CGRect(x: CGFloat(x) * cell, y: CGFloat(y) * cell, width: cell + 0.5, height: cell + 0.5)),
                                     with: .color(Self.colors[key] ?? .clear))
                    }
                }
            }
            .clipShape(RoundedRectangle(cornerRadius: proxy.size.width * 0.2, style: .continuous))
            .padding(inset)
        }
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
