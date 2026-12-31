import AppKit
import SwiftUI
import SoftmaxCore

/// Test-only rendering entry point: real production views with explicit deterministic
/// fixtures, no TCC, capture, updater, persistence or network side effects.
@MainActor enum DesignSnapshots {
    static func run(to directory: String) throws {
        let root = URL(fileURLWithPath: directory, isDirectory: true)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        let arguments = ProcessInfo.processInfo.arguments
        // Targeted baseline regeneration must not require unrelated native menus.
        // The default invocation still captures and validates the full matrix.
        let conversationOnly = arguments.contains("--design-snapshots-conversation-only")
        let scaleFlag = "--design-snapshot-scale"
        guard let scaleIndex = arguments.firstIndex(of: scaleFlag) else {
            // AppKit text-field measurement state can outlive a window. Never host
            // different scales in one process; retain the existing CLI/workflow.
            var manifest: [String] = []
            for scale in ["1.0", "1.6"] {
                guard let executable = Bundle.main.executableURL else { throw CocoaError(.fileNoSuchFile) }
                let process = Process()
                process.executableURL = executable
                // Read-only snapshot children must not inherit settings written
                // by the mutable UI test. Never change persistent defaults here.
                process.arguments = childArguments(arguments, scale: scale)
                try process.run()
                process.waitUntilExit()
                guard process.terminationReason == .exit, process.terminationStatus == 0 else {
                    throw CocoaError(.fileWriteUnknown, userInfo: [NSLocalizedDescriptionKey: "Native snapshot scale group failed: \(scale)"])
                }
                let path = root.appendingPathComponent("manifest-\(scale).json")
                guard let keys = try JSONSerialization.jsonObject(with: Data(contentsOf: path)) as? [String] else {
                    throw CocoaError(.fileReadCorruptFile)
                }
                manifest.append(contentsOf: keys)
                try FileManager.default.removeItem(at: path)
            }
            if conversationOnly {
                guard manifest.count == 8, Set(manifest).count == 8 else { throw CocoaError(.fileReadCorruptFile) }
            } else {
                guard manifest.count == 137, Set(manifest).count == 137 else { throw CocoaError(.fileReadCorruptFile) }
            }
            try JSONSerialization.data(withJSONObject: manifest.sorted(), options: [.prettyPrinted]).write(to: root.appendingPathComponent("manifest.json"))
            return
        }
        guard arguments.count > scaleIndex + 1, ["1.0", "1.6"].contains(arguments[scaleIndex + 1]) else {
            throw CocoaError(.fileReadCorruptFile)
        }
        let scaleGroup = arguments[scaleIndex + 1]
        // Asset compilation and precedence are acceptance assertions, not visual guesses.
        for state in MenuPresentation.allCases {
            let names = ["menu-\(state.rawValue)"] + ([MenuPresentation.listening, .speaking].contains(state) ? (0..<4).map { "menu-\(state.rawValue)-\($0)" } : [])
            for name in names {
                guard let image = NSImage(named: name), image.isTemplate, image.size.width == 18, image.size.height == 18 else {
                    throw CocoaError(.fileReadCorruptFile, userInfo: [NSLocalizedDescriptionKey: "Missing or invalid native template: \(name); loaded=\(String(describing: NSImage(named: name)))"])
                }
            }
        }
        for activity in [AppState.listening, .speaking, .thinking] {
            guard MenuPresentation.resolve(activity: activity, hasError: true, hubConnected: false, updateAvailable: true).rawValue == activity.rawValue else { throw CocoaError(.validationMultipleErrors) }
        }
        guard MenuPresentation.resolve(activity: .idle, hasError: true, hubConnected: false, updateAvailable: true) == .error,
              MenuPresentation.resolve(activity: .idle, hasError: false, hubConnected: false, updateAvailable: true) == .offline,
              MenuPresentation.resolve(activity: .idle, hasError: false, hubConnected: true, updateAvailable: true) == .update,
              MenuPresentation.resolve(activity: .idle, hasError: false, hubConnected: true, updateAvailable: false) == .idle else { throw CocoaError(.validationMultipleErrors) }
        var manifest: [String] = []
        for scheme in [ColorScheme.light, .dark] {
            for contrast in [ColorSchemeContrast.standard, .increased] {
                let theme = "\(scheme == .dark ? "dark" : "light")\(contrast == .increased ? "-contrast" : "")"
                @MainActor func capture<V: View>(_ name: String, _ size: NSSize, _ view: V) throws {
                    guard name.hasSuffix("-large") == (scaleGroup == "1.6") else { return }
                    guard includes(name, dark: scheme == .dark, increasedContrast: contrast == .increased) else { return }
                    let key = "\(theme)-\(name)"
                    try renderSnapshot(view, size: size, scheme: scheme, contrast: contrast, key: key, root: root)
                    manifest.append(key)
                }
                let model = ShellModel()
                if conversationOnly {
                    model.permissions = PermissionSnapshot(microphone: .granted, inputMonitoring: .granted)
                    try capture("conversation", NSSize(width: 320, height: 96), BabybearComposerView(model: model, state: BubbleState(), dismiss: {}))
                    try capture("conversation-large", NSSize(width: 368, height: 128), BabybearComposerView(model: model, state: BubbleState(), dismiss: {}).environment(\.softmaxTextScale, 1.6))
                    continue
                }
                let commands = SoftmaxCommand.catalog(settings: { _ in }, summonCoglet: {}, about: {})
                for query in ["", "microphone", "no-such-command"] {
                    let name = query.isEmpty ? "commands" : query == "microphone" ? "commands-filtered" : "commands-empty"
                    try capture(name, NSSize(width: 460, height: 480), CommandPaletteView(commands: commands, dismiss: {}, query: query))
                    // A fixed screen area (that of the 1024x768 runner), so the
                    // references do not depend on the capturing Mac's display.
                    let available = CGSize(width: 984, height: 606)
                    let largeSize = CommandPaletteMetrics.size(textScale: 1.6, available: available)
                    try capture(name + "-large", largeSize, CommandPaletteView(commands: commands, dismiss: {}, query: query,
                        availableSize: available).environment(\.softmaxTextScale, 1.6))
                }
                for step in 0..<3 {
                    model.onboardingStep = step
                    try capture("onboarding-\(step)", NSSize(width: 620, height: 600), OnboardingView(model: model, openSettings: {}, finish: {}))
                    try capture("onboarding-\(step)-large", NSSize(width: 620, height: 600), OnboardingView(model: model, openSettings: {}, finish: {}).environment(\.softmaxTextScale, 1.6))
                }
                for permission in PermissionStatus.allCases {
                    model.permissions = PermissionSnapshot(microphone: permission, inputMonitoring: permission)
                    model.onboardingStep = 1
                    try capture("onboarding-voice-\(permission.rawValue)", NSSize(width: 620, height: 600), OnboardingView(model: model, openSettings: {}, finish: {}))
                }
                for status in [LoginItemStatus.disabled, .enabled, .requiresApproval, .unavailable, .unknown] {
                    model.loginItem = status
                    model.onboardingStep = 2
                    try capture("onboarding-login-\(status.rawValue)", NSSize(width: 620, height: 600), OnboardingView(model: model, openSettings: {}, finish: {}))
                }
                // Prepare the real raster batch before mounting the hosting graph.
                // Metal asset/pipeline creation is setup, not a changing frame. Keep
                // the three-frame, two-second stability proof below unchanged.
                let avatarPictures = AvatarPictures()
                avatarPictures.load(looks: model.bears)
                for tab in SettingsTab.allCases {
                    model.selectedTab = tab
                    // All of Plugins, because its widest rows are far down the page.
                    try capture("settings-\(tab.route)", NSSize(width: 760, height: tab == .plugins ? 1720 : 540), SettingsView(model: model, avatarPictures: avatarPictures))
                    try capture("settings-\(tab.route)-large", NSSize(width: 760, height: 540), SettingsView(model: model, avatarPictures: avatarPictures).environment(\.softmaxTextScale, 1.6))
                }
                for state in HUDPresentation.allCases {
                    try capture("hud-\(state.rawValue)", NSSize(width: 320, height: 88), TalkHUDView(state: state, level: 0.4, elapsed: 8, hotkey: "Right Option"))
                    try capture("hud-\(state.rawValue)-large", NSSize(width: 320, height: 141), TalkHUDView(state: state, level: 0.4, elapsed: 8, hotkey: "Right Option").environment(\.softmaxTextScale, 1.6))
                }
                let statusMenu = SoftmaxStatusMenu(model: model, summonCoglet: {},
                    settings: {}, about: {}, quit: {}, searchCommands: {}, dismissOverlay: {})
                defer { statusMenu.removeSnapshotStatusItem() }
                for state in MenuPresentation.allCases {
                    let suffix = scaleGroup == "1.6" ? "-large" : ""
                    let key = "\(theme)-menu-\(state.rawValue)\(suffix)"
                    if includes("menu-\(state.rawValue)\(suffix)", dark: scheme == .dark, increasedContrast: contrast == .increased) {
                        try renderMenuSnapshot(statusMenu, state: state, scheme: scheme, contrast: contrast,
                            key: key, root: root)
                        manifest.append(key)
                    }
                    try capture("template-\(state.rawValue)", NSSize(width: 36, height: 36), MenuTemplate(state: state).padding(9).modifier(SoftmaxTheme()))
                }
                model.permissions = PermissionSnapshot(microphone: .granted, inputMonitoring: .granted)
                try capture("conversation", NSSize(width: 320, height: 96), BabybearComposerView(model: model, state: BubbleState(), dismiss: {}))
                try capture("conversation-large", NSSize(width: 368, height: 128), BabybearComposerView(model: model, state: BubbleState(), dismiss: {}).environment(\.softmaxTextScale, 1.6))
                let host = FaceHost(shell: model)
                host.healRouterForDesignSnapshot()
                try capture("face-idle", NSSize(width: 120, height: 120), FacePanelView(host: host, hide: {}, resize: {}))
                try capture("face-idle-large", NSSize(width: 120, height: 120), FacePanelView(host: host, hide: {}, resize: {}).environment(\.softmaxTextScale, 1.6))
                for (name, state) in [("listening", FaceState.listening(level: 0.4)), ("thinking", .thinking), ("speaking", .speaking(level: 0.4))] {
                    host.driver.setState(state)
                    try capture("face-\(name)", NSSize(width: 120, height: 120), FacePanelView(host: host, hide: {}, resize: {}))
                    try capture("face-\(name)-large", NSSize(width: 120, height: 120), FacePanelView(host: host, hide: {}, resize: {}).environment(\.softmaxTextScale, 1.6))
                }
                for expression in ["happy", "concerned"] {
                    host.driver.setState(.idle)
                    try host.driver.setExpression(expression, intensity: 1000, durationMS: 60000)
                    try capture("face-\(expression)", NSSize(width: 120, height: 120), FacePanelView(host: host, hide: {}, resize: {}))
                    try capture("face-\(expression)-large", NSSize(width: 120, height: 120), FacePanelView(host: host, hide: {}, resize: {}).environment(\.softmaxTextScale, 1.6))
                }
                host.driver.reset()
                try capture("app-icons", NSSize(width: 220, height: 240), appIcons(host: host, expanded: false))
                try capture("app-icons-expanded", NSSize(width: 320, height: 420), appIcons(host: host, expanded: true))
                // Review images only: written beside the matrix for the CI artifact, with no
                // reference and no manifest entry.
                if scaleGroup == "1.0", contrast == .standard {
                    for connected in [true, false] {
                        let key = "\(theme)-review-place-\(connected ? "connected" : "unconnected")"
                        try renderSnapshot(placeIcon(host: host, connected: connected), size: NSSize(width: 220, height: 240),
                                           scheme: scheme, contrast: contrast, key: key, root: root)
                    }
                }
                try capture("about", NSSize(width: 420, height: 420), AboutView())
                try capture("about-licenses", NSSize(width: 420, height: 480), AboutView(licenses: true))
                try capture("about-large", NSSize(width: 420, height: 420), AboutView().environment(\.softmaxTextScale, 1.6))
                try capture("about-licenses-large", NSSize(width: 420, height: 480), AboutView(licenses: true).environment(\.softmaxTextScale, 1.6))
            }
        }
        try JSONSerialization.data(withJSONObject: manifest.sorted(), options: [.prettyPrinted]).write(to: root.appendingPathComponent("manifest-\(scaleGroup).json"))
    }

    /// Icons in their real position over the head. No native app icons: those vary by macOS version.
    private static func appIcons(host: FaceHost, expanded: Bool) -> some View {
        let browser = RunningCompanionApp(bundleID: "com.example.browser", name: "Browser", pid: -1)
        let game = RunningCompanionApp(bundleID: "java:minecraft-client", name: "java", pid: -1)
        let update = HubPendingDomainUpdate(domain: "minecraft", badge: .init(symbol: "M", label: "Minecraft"), count: 5, items: [
            .init(id: "5", text: "Creeper near the base."),
            .init(id: "4", text: "I finished the stone wall on the north side. There is enough cobblestone left for the tower, so I can start on that next if you like."),
            .init(id: "3", text: "Night is falling."),
            .init(id: "2", text: "Iron smelted."),
            .init(id: "1", text: "Found a cave.")
        ])
        let state = DomainUpdateBubblesState()
        // Collapsed also covers an app in front that is reachable only through computer use.
        let notes = RunningCompanionApp(bundleID: "com.example.notes", name: "Notes", pid: -1)
        state.icons = CompanionApps.icons(
            context: .init(foreground: expanded ? game : notes, running: [browser, game, notes],
                           domains: ["minecraft"], browserBundleID: browser.bundleID),
            pending: [update])
        if expanded {
            let unread = UnreadBubbles(update)
            state.unread = unread
            state.bubblesHeight = UnreadBubblesView.naturalHeight(unread)
        }
        let size = DomainUpdateBubblesLayout.panelSize(icons: state.icons, bubblesHeight: state.bubblesHeight)
        return VStack(spacing: 0) {
            Spacer(minLength: 0)
            DomainUpdateBubblesView(state: state, onSelectIcon: { _ in }, actions: .init())
                .frame(width: size.width, height: size.height)
            FacePanelView(host: host, hide: {}, resize: {}).frame(width: 120, height: 120)
        }
        .frame(maxWidth: .infinity)
    }

    /// The place in front at its real size: a connected page, or an ordinary one.
    private static func placeIcon(host: FaceHost, connected: Bool) -> some View {
        let state = DomainUpdateBubblesState()
        state.icons = [.init(id: "https://example.com", label: "Example (example.com)", symbol: "E",
                             app: nil, pending: nil, isForeground: true, isConnected: connected)]
        let size = DomainUpdateBubblesLayout.panelSize(icons: state.icons, bubblesHeight: 0)
        return VStack(spacing: 0) {
            Spacer(minLength: 0)
            DomainUpdateBubblesView(state: state, onSelectIcon: { _ in }, actions: .init())
                .frame(width: size.width, height: size.height)
            FacePanelView(host: host, hide: {}, resize: {}).frame(width: 120, height: 120)
        }
        .frame(maxWidth: .infinity)
    }

    /// Keep each state in light, representative dark enum layouts, and one
    /// contrast/large-text representative per surface. Mirrors expected_keys().
    static func includes(_ name: String, dark: Bool, increasedContrast: Bool) -> Bool {
        let large = name.hasSuffix("-large")
        let base = large ? String(name.dropLast(6)) : name
        let representatives: Set<String> = ["settings-privacy", "onboarding-0", "menu-idle", "commands", "about", "conversation"]
        if increasedContrast || large { return representatives.contains(base) }
        guard dark else { return true }
        if base.hasPrefix("onboarding-voice-") {
            return ["onboarding-voice-granted", "onboarding-voice-denied"].contains(base)
        }
        if base.hasPrefix("onboarding-login-") {
            return ["onboarding-login-disabled", "onboarding-login-enabled"].contains(base)
        }
        if base.hasPrefix("menu-") {
            return ["menu-idle", "menu-update", "menu-error"].contains(base)
        }
        return true
    }

    static func childArguments(_ arguments: [String], scale: String) -> [String] {
        var result = Array(arguments.dropFirst())
        for key in ["-appearance", "-textScale", "-talkToggle"] {
            while let index = result.firstIndex(of: key) {
                result.remove(at: index)
                if index < result.count { result.remove(at: index) }
            }
        }
        return result + ["-appearance", "System", "-textScale", "1.0", "-talkToggle", "NO",
                         "--design-snapshot-scale", scale]
    }

    private static func renderMenuSnapshot(_ owner: SoftmaxStatusMenu, state: MenuPresentation,
                                           scheme: ColorScheme, contrast: ColorSchemeContrast,
                                           key: String, root: URL) throws {
        let name: NSAppearance.Name = contrast == .increased
            ? (scheme == .dark ? .accessibilityHighContrastDarkAqua : .accessibilityHighContrastAqua)
            : (scheme == .dark ? .darkAqua : .aqua)
        guard let appearance = NSAppearance(named: name), let screen = NSScreen.main else {
            throw CocoaError(.fileWriteUnknown, userInfo: [NSLocalizedDescriptionKey: "No native menu appearance or screen: \(key)"])
        }
        let frame = screen.visibleFrame
        let pointer = NSEvent.mouseLocation
        // Place the menu away from the stationary cursor so it opens unhighlighted.
        // Start near the top, as a status item does. Mid-screen placement
        // makes AppKit scroll the menu and clips the final Quit row in captures.
        let origin = NSPoint(x: pointer.x < frame.midX ? frame.midX + 16 : frame.minX + 16, y: frame.maxY - 16)
        let bytes = try owner.withSnapshotMenu(state: state, appearance: appearance) { menu in
            let existing = Set(NSApp.windows.filter(\.isVisible).map(\.windowNumber))
            let capture = MenuCapture(menu: menu, existingWindows: existing)
            let timer = Timer(timeInterval: 0.05, repeats: true) { [capture] timer in
                if MainActor.assumeIsolated({ capture.sample() }) { timer.invalidate() }
            }
            RunLoop.main.add(timer, forMode: .common)
            RunLoop.main.add(timer, forMode: .eventTracking)
            defer { timer.invalidate() }
            // popUp returns only after the event-tracking timer closes the menu.
            _ = menu.popUp(positioning: nil, at: origin, in: nil)
            guard let bytes = capture.bytes else {
                throw CocoaError(.fileWriteUnknown, userInfo: [NSLocalizedDescriptionKey: "Native menu bitmap did not settle: \(key)"])
            }
            return bytes
        }
        try bytes.write(to: root.appendingPathComponent(key + ".png"))
    }

    @MainActor
    private final class MenuCapture {
        let menu: NSMenu
        let existingWindows: Set<Int>
        let started = ProcessInfo.processInfo.systemUptime
        var previous: Data?
        var identicalFrames = 0
        private(set) var bytes: Data?

        init(menu: NSMenu, existingWindows: Set<Int>) {
            self.menu = menu
            self.existingWindows = existingWindows
        }

        /// Returns true once capture is finished and the caller should stop sampling.
        func sample() -> Bool {
            let elapsed = ProcessInfo.processInfo.systemUptime - started
            if elapsed >= 2 {
                menu.cancelTracking()
                return true
            }
            guard elapsed >= 0.2, menu.highlightedItem == nil else { return false }
            let windows = NSApp.windows.filter {
                $0.isVisible && !existingWindows.contains($0.windowNumber)
                    && NSStringFromClass(type(of: $0)).contains("Menu")
            }
            // Native menu rows are composited by AppKit outside contentView's
            // cacheDisplay tree. Capture only our menu window, never the desktop.
            guard windows.count == 1, let window = windows.first,
                  let image = CGWindowListCreateImage(.null, .optionIncludingWindow,
                    CGWindowID(window.windowNumber), [.boundsIgnoreFraming, .nominalResolution]) else { return false }
            let bitmap = NSBitmapImageRep(cgImage: image)
            guard let frame = bitmap.representation(using: .png, properties: [:]) else { return false }
            identicalFrames = frame == previous ? identicalFrames + 1 : 1
            previous = frame
            guard identicalFrames >= 3 else { return false }
            bytes = frame
            menu.cancelTracking()
            return true
        }
    }

    private static func renderSnapshot<V: View>(
        _ view: V, size: NSSize, scheme: ColorScheme,
        contrast: ColorSchemeContrast, key: String, root: URL
    ) throws {
        // Each fixture owns a fresh window and hosting graph. Drain native
        // autoreleases before constructing the next fixture/scale.
        try autoreleasepool {
            let hosting = NSHostingView(rootView: view
                .frame(width: size.width, height: size.height, alignment: .topLeading)
                .background(scheme == .dark ? SoftmaxDesignTokens.Dark.background : SoftmaxDesignTokens.Light.background)
                .environment(\.colorScheme, scheme)
                .environment(\.softmaxHighContrast, contrast == .increased)
                .environment(\.softmaxFreezeMotion, true))
            let window = NSWindow(contentRect: NSRect(origin: .zero, size: size), styleMask: [.borderless], backing: .buffered, defer: false)
            window.appearance = NSAppearance(named: contrast == .increased ? (scheme == .dark ? .accessibilityHighContrastDarkAqua : .accessibilityHighContrastAqua) : (scheme == .dark ? .darkAqua : .aqua))
            window.isReleasedWhenClosed = false
            // End all fixture-owned AppKit state even if settling or writing fails.
            defer {
                window.endEditing(for: nil)
                window.makeFirstResponder(nil)
                window.contentView = nil
                window.close()
            }
            window.contentView = hosting
            hosting.frame = NSRect(origin: .zero, size: size)
            window.orderBack(nil)
            // SwiftUI/AppKit may defer intrinsic TextField sizing and autofocus
            // beyond one run-loop turn. Require three identical consecutive rasters
            // after a minimum settling interval, rather than capturing a 40 ms race.
            // This affects fixtures only; production keyboard focus stays unchanged.
            let started = Date()
            var previous: Data?
            var penultimate: Data?
            var identicalFrames = 0
            var stable: Data?
            while Date().timeIntervalSince(started) < 2 {
                RunLoop.current.run(until: Date().addingTimeInterval(0.05))
                // AppKit can initially reserve a legacy scroller gutter before
                // adopting the runner's overlay preference. Pin fixture scroll
                // geometry explicitly; leave production/user preferences alone.
                @MainActor func normalizeScrollers(_ view: NSView) {
                    if let scroll = view as? NSScrollView, scroll.scrollerStyle != .overlay {
                        print("Normalizing legacy scroller in native snapshot: \(key)")
                        scroll.scrollerStyle = .overlay
                    }
                    for child in view.subviews { normalizeScrollers(child) }
                }
                normalizeScrollers(hosting)
                hosting.layoutSubtreeIfNeeded()
                if let editor = window.firstResponder as? NSTextView {
                    editor.setSelectedRange(NSRange(location: 0, length: 0))
                }
                window.display()
                guard let bitmap = hosting.bitmapImageRepForCachingDisplay(in: hosting.bounds) else {
                    throw CocoaError(.fileWriteUnknown)
                }
                hosting.cacheDisplay(in: hosting.bounds, to: bitmap)
                guard let bytes = bitmap.representation(using: NSBitmapImageRep.FileType.png, properties: [:]) else { throw CocoaError(.fileWriteUnknown) }
                identicalFrames = bytes == previous ? identicalFrames + 1 : 1
                penultimate = previous
                previous = bytes
                if identicalFrames >= 3 && Date().timeIntervalSince(started) >= 0.2 {
                    stable = bytes
                    break
                }
            }
            guard let bytes = stable else {
                // Diagnostic only, never a manifest entry or accepted reference.
                // Preserve the actual failing raster so a failed settle can be
                // inspected rather than guessed from a missing-actual report.
                // Keep the adjacent sample too: a single last image cannot
                // distinguish moving content from layout or PNG encoding drift.
                // Both remain diagnostics, outside the accepted manifest.
                if let penultimate {
                    try penultimate.write(to: root.appendingPathComponent(key + "-unsettled-previous.png"))
                }
                if let previous {
                    try previous.write(to: root.appendingPathComponent(key + "-unsettled.png"))
                }
                throw CocoaError(.fileWriteUnknown, userInfo: [NSLocalizedDescriptionKey: "Native snapshot did not settle: \(key)"])
            }
            try bytes.write(to: root.appendingPathComponent(key + ".png"))
        }
    }
}

private struct MenuTemplate: View {
    var state: MenuPresentation
    var body: some View {
        Image("menu-\(state.rawValue)").renderingMode(.template)
            .resizable().frame(width: 18, height: 18).accessibilityHidden(true)
    }
}
