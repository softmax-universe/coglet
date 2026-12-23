import AppKit
import QuartzCore
import SwiftUI
import SoftmaxCore

enum DomainUpdateBubblesLayout {
    static let maxBobAmplitude: CGFloat = 2
    static let overheadGap: CGFloat = 0

    static func panelSize(icons: [CompanionAppIcon], bubblesHeight: CGFloat,
                          visibleHeight: CGFloat = UnreadBubblesView.maxHeight) -> CGSize {
        let iconWidth = CompanionIconLayout.rowWidth(icons)
        guard bubblesHeight > 0 else { return CGSize(width: iconWidth, height: CompanionIconLayout.rowHeight) }
        return CGSize(width: max(UnreadBubblesView.width + UnreadBubblesView.margin * 2, iconWidth),
                      height: CompanionIconLayout.rowHeight + min(bubblesHeight, visibleHeight))
    }

    /// What fits beside the head, on whichever side has more room, so bubbles never cover it.
    static func visibleHeight(anchor: CGRect, in visibleFrame: CGRect) -> CGFloat {
        let room = max(visibleFrame.maxY - anchor.maxY, anchor.minY - visibleFrame.minY)
        return min(UnreadBubblesView.maxHeight, max(80, room - overheadGap - CompanionIconLayout.rowHeight))
    }

    /// Keeps the icons over the head when a screen edge pushes the wider bubbles aside.
    static func iconOffset(anchor: CGRect, frame: CGRect, icons: [CompanionAppIcon]) -> CGFloat {
        let slack = max(0, (frame.width - CompanionIconLayout.rowWidth(icons)) / 2)
        return min(max(anchor.midX - frame.midX, -slack), slack)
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
    /// Bubbles for one app: the one in front, or the one whose icon was clicked.
    @Published var unread: UnreadBubbles?
    @Published var bubblesHeight: CGFloat = 0
    @Published var visibleHeight = UnreadBubblesView.maxHeight
    @Published var iconOffset: CGFloat = 0
    /// No room above the head: rows are mirrored so icons stay nearest to it.
    @Published var isBelowHead = false
}

/// Floating icons above Babybear for the apps the cogent is using, foreground app largest and in
/// front; clicking one brings its app forward. The foreground app shows its unread updates as
/// dismissible bubbles. Another app has a dot instead, and clicking its icon shows its bubbles.
/// Clicking the icon again hides them until something new arrives; clicking a bubble opens the
/// app's updates as a reply.
/// The panel is excluded from `SoftmaxApp.appWindows` and screen capture.
@MainActor
final class DomainUpdateBubblesOverlay {
    private let model: ShellModel
    private var panel: NSPanel?
    private var floatingView: NSView?
    private var reduceMotionObserver: NSObjectProtocol?
    private var textScaleObserver: NSObjectProtocol?
    private var lastInput: (apps: CompanionAppContext, updates: [HubPendingDomainUpdate], anchor: CGRect?)?
    private var imagePIDs: [String: Int32] = [:]
    /// App whose icon was clicked to show its bubbles, until another app comes to the front.
    private var pickedDomain: String?
    /// App whose stack is open.
    private var openStack: String?
    /// Updates as they were when the user hid their bubbles.
    private var hidden: [String: HubPendingDomainUpdate] = [:]
    private var measured: (unread: UnreadBubbles, scale: Double)?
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
        textScaleObserver = NotificationCenter.default.addObserver(
            forName: UserDefaults.didChangeNotification, object: nil, queue: .main
        ) { [weak self] _ in
            Task { @MainActor in self?.textScaleMayHaveChanged() }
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
        // Text and close buttons hold still.
        guard isVisible, state.unread == nil, !NSWorkspace.shared.accessibilityDisplayShouldReduceMotion else {
            floatingView?.layer?.removeAnimation(forKey: Self.floatKey)
            return
        }
        if !isFloating { floatingView?.layer?.add(Self.floatAnimation(), forKey: Self.floatKey) }
    }

    func sync(apps: CompanionAppContext, updates: [HubPendingDomainUpdate], anchor: CGRect?) {
        if let lastInput, lastInput.apps.foreground != apps.foreground { pickedDomain = nil }
        lastInput = (apps, updates, anchor)
        let icons = CompanionApps.icons(context: apps, pending: updates)
        syncImages(icons)
        if state.icons != icons { state.icons = icons }
        syncReadoutEscapeMonitor()
        let shown = !icons.isEmpty && (model.faceHost.visible || model.orbEnabled) && anchor != nil
        if let pickedDomain, !updates.contains(where: { $0.domain == pickedDomain }) { self.pickedDomain = nil }
        // Updates vanish while the router is away and return unchanged, so keep what can be compared.
        hidden = hidden.filter { domain, earlier in
            !earlier.items.isEmpty || updates.contains { $0.domain == domain }
        }
        syncBubbles(shown ? bubbleUpdate(icons) : nil)
        guard shown, let anchor else {
            panel?.orderOut(nil)
            syncFloatAnimation()
            return
        }
        let target = ensurePanel()
        syncPanelAppearance(target)
        let center = CGPoint(x: anchor.midX, y: anchor.midY)
        let screen = NSScreen.screens.first(where: { $0.frame.contains(center) }) ?? NSScreen.main
        if let visibleFrame = screen?.visibleFrame {
            let visibleHeight = DomainUpdateBubblesLayout.visibleHeight(anchor: anchor, in: visibleFrame)
            if state.visibleHeight != visibleHeight { state.visibleHeight = visibleHeight }
            let size = DomainUpdateBubblesLayout.panelSize(icons: icons, bubblesHeight: state.bubblesHeight,
                                                           visibleHeight: visibleHeight)
            let frame = OrbGeometry.overheadFrame(
                anchor: anchor,
                size: size,
                in: visibleFrame,
                gap: DomainUpdateBubblesLayout.overheadGap
            )
            let below = frame.midY < anchor.midY
            if state.isBelowHead != below { state.isBelowHead = below }
            let offset = DomainUpdateBubblesLayout.iconOffset(anchor: anchor, frame: frame, icons: icons)
            if state.iconOffset != offset { state.iconOffset = offset }
            if target.frame != frame { target.setFrame(frame, display: true) }
        }
        if !target.isVisible { target.orderFrontRegardless() }
        syncFloatAnimation()
    }

    private func bubbleUpdate(_ icons: [CompanionAppIcon]) -> HubPendingDomainUpdate? {
        if let picked = icons.first(where: { $0.pending != nil && $0.pending?.domain == pickedDomain }) { return picked.pending }
        guard let update = icons.first(where: \.isForeground)?.pending, update.count > 0 else { return nil }
        if let earlier = hidden[update.domain], !update.hasNews(since: earlier) { return nil }
        return update
    }

    private func syncBubbles(_ update: HubPendingDomainUpdate?) {
        if openStack != nil, openStack != update?.domain { openStack = nil }
        let unread = update.map { UnreadBubbles($0, expanded: openStack == $0.domain) }
        if unread?.isExpanded != true { openStack = nil }
        if state.unread != unread { state.unread = unread }
        guard let unread else {
            measured = nil
            if state.bubblesHeight != 0 { state.bubblesHeight = 0 }
            return
        }
        // Measuring lays the text out, so do it only when the text or its size changed.
        let scale = UserDefaults.standard.double(forKey: "textScale")
        guard measured?.unread != unread || measured?.scale != scale else { return }
        measured = (unread, scale)
        state.bubblesHeight = UnreadBubblesView.naturalHeight(unread)
    }

    /// Brings the app forward, and shows or hides its unread updates.
    func selectIcon(_ id: String) {
        let icon = state.icons.first { $0.id == id }
        if let app = icon?.app { bringToFront(app) }
        pickedDomain = nil
        if let update = icon?.pending {
            if state.unread?.domain == update.domain {
                hidden[update.domain] = update
            } else {
                hidden[update.domain] = nil
                pickedDomain = update.domain
            }
        }
        resync()
    }

    private func textScaleMayHaveChanged() {
        guard let measured, measured.scale != UserDefaults.standard.double(forKey: "textScale") else { return }
        resync()
    }

    func setStackExpanded(_ expanded: Bool) {
        openStack = expanded ? state.unread?.domain : nil
        resync()
    }

    /// An older router cannot drop single updates, so its summary only hides.
    func dismiss(_ id: String) {
        guard let domain = state.unread?.domain else { return }
        guard id.isEmpty else {
            model.dismissDomainUpdates(domain: domain, ids: [id])
            return
        }
        hidden[domain] = lastInput?.updates.first { $0.domain == domain }
        pickedDomain = nil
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
        pickedDomain = nil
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
        state.icons = []; state.images = [:]; state.unread = nil; state.bubblesHeight = 0
        lastInput = nil; imagePIDs = [:]; pickedDomain = nil; openStack = nil; hidden = [:]; measured = nil
        if let panel {
            panel.orderOut(nil)
            SoftmaxWindowExclusionRegistry.shared.unregister(panel)
        }
        panel = nil
        floatingView = nil
        if let reduceMotionObserver { NSWorkspace.shared.notificationCenter.removeObserver(reduceMotionObserver) }
        reduceMotionObserver = nil
        if let textScaleObserver { NotificationCenter.default.removeObserver(textScaleObserver) }
        textScaleObserver = nil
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
            rootView: SoftmaxWindowRoot(paintsBackground: false) {
                DomainUpdateBubblesView(
                    state: state,
                    onSelectIcon: { [weak self] in self?.selectIcon($0) },
                    actions: .init(
                        dismiss: { [weak self] in self?.dismiss($0) },
                        open: { [weak self] in
                            guard let self, let domain = self.state.unread?.domain else { return }
                            self.selectDomain(domain)
                        },
                        setExpanded: { [weak self] in self?.setStackExpanded($0) }))
            }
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
    let actions: UnreadBubblesActions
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
        VStack(spacing: 0) {
            if state.isBelowHead {
                iconRow
                bubbles
            } else {
                bubbles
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
                                       isExpanded: icon.pending != nil && state.unread?.domain == icon.pending?.domain, isDark: effectiveDark,
                                       action: { onSelectIcon(icon.id) })
                    // SwiftUI's y grows downward from the row's middle.
                    .offset(x: slot.center.x, y: CompanionIconLayout.rowHeight / 2 - slot.center.y)
                    .zIndex(icon.isForeground ? 100 : Double(-index))
            }
        }
        .frame(width: CompanionIconLayout.rowWidth(state.icons), height: CompanionIconLayout.rowHeight)
        .offset(x: state.iconOffset)
        .zIndex(1)
    }

    @ViewBuilder private var bubbles: some View {
        if let unread = state.unread {
            UnreadBubblesView(unread: unread, isBelowHead: state.isBelowHead,
                              contentHeight: state.bubblesHeight, visibleHeight: state.visibleHeight, actions: actions)
        }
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
                    if icon.unread > 0, !isExpanded {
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
