import AppKit
import SwiftUI
import SoftmaxAppSurface

extension Notification.Name {
    static let softmaxFilterInput = Notification.Name("SoftmaxFilterInput")
}

/// One command shows or hides Babybear, whichever applies now.
enum BabybearCommand {
    static func title(visible: Bool) -> String { visible ? "Hide Babybear" : "Show Babybear" }
}

struct SoftmaxCommand: Identifiable {
    let id: String
    let title: String
    let keywords: String
    let action: () -> Void
    static func matching(_ query: String, in commands: [Self]) -> [Self] {
        commands.filter { SearchMatch.matches(query, title: $0.title, keywords: $0.keywords) }
    }

    static func catalog(settings: @escaping (SettingsTab) -> Void, summonCoglet: @escaping () -> Void,
                        about: @escaping () -> Void, openConsole: @escaping () -> Void = {},
                        hideFace: (() -> Void)? = nil, typeToBabybear: @escaping () -> Void = {},
                        bears: BearLooks? = nil) -> [Self] {
        let next = bears?.offered == true ? bears : nil
        let nextBear: (() -> Void)? = next.map { looks in { looks.nextBear() } }
        let nextBearColors: (() -> Void)? = next.flatMap { looks in looks.schemeApplies ? { looks.nextScheme() } : nil }
        return SettingsTab.allCases.map { tab in
            // Route tokens keep punctuation in display titles out of control IDs.
            Self(id: "settings-\(tab.route.capitalized)", title: "Settings → \(tab.rawValue)", keywords: tab.keywords, action: { settings(tab) })
        } + [
            Self(id: "console", title: "Console…", keywords: "console observatory coglet graph telemetry logs metrics", action: openConsole),
            Self(id: "summon-coglet", title: BabybearCommand.title(visible: hideFace != nil),
                 keywords: "summon babybear bear show hide cogent coglet companion expression conversation voice talk speech",
                 action: hideFace ?? summonCoglet),
            Self(id: "type-to-babybear", title: "Type to Babybear",
                 keywords: "type typing babybear bear chat message draft text", action: typeToBabybear),
            Self(id: "about", title: "About Softmax", keywords: "version licences licenses support source", action: about)
        ] + ([
            nextBear.map { Self(id: "next-bear", title: "Next bear",
                                keywords: "babybear bear switch change character avatar", action: $0) },
            nextBearColors.map { Self(id: "next-bear-colors", title: "Next bear colors",
                                      keywords: "babybear bear switch change color colour scheme", action: $0) }
        ] as [Self?]).compactMap { $0 }
    }
}

/// Registers with the app control registry when a model is supplied (design
/// snapshots pass none); the same action closure serves user and adapter paths.
struct OptionalCogletButton: View {
    let title: String, id: String, window: String, route: String
    let model: ShellModel?
    let action: () -> Void
    init(_ title: String, id: String, model: ShellModel?, window: String, route: String, action: @escaping () -> Void) {
        self.title = title; self.id = id; self.model = model; self.window = window; self.route = route; self.action = action
    }
    var body: some View {
        if let model {
            CogletButton(title, id: id, registry: model.appControls, window: window, route: route,
                failure: model.appControlFailure, action: action)
        } else {
            Button(title, action: action)
        }
    }
}

private struct PaletteRow<Label: View>: View {
    let command: SoftmaxCommand
    let model: ShellModel?
    let action: () -> Void
    @ViewBuilder let label: Label
    var body: some View {
        if let model {
            Button(action: action) { label }.buttonStyle(.plain)
                .coglet(id: "command_palette.command.\(command.id)", registry: model.appControls, window: "command_palette",
                    route: "commands", role: "button", label: command.title, verbs: ["press"],
                    value: { .map([.init("kind", .text("none"))]) }, failure: model.appControlFailure,
                    invoke: { _ in action() })
        } else {
            Button(action: action) { label }.buttonStyle(.plain)
        }
    }
}

private struct PaletteSearchRegistration: ViewModifier {
    let model: ShellModel?
    @Binding var query: String
    let focused: () -> Bool
    let focus: () -> Void
    @State private var anchor = NativeFieldAnchor()
    func body(content: Content) -> some View {
        if let model {
            content.background(NativeFieldProbe(anchor: anchor).accessibilityHidden(true)).coglet(id: "command_palette.search", registry: model.appControls, window: "command_palette",
                route: "commands", role: "text_field", label: "Search commands and settings", verbs: ["type_text"],
                value: { .map([.init("kind", .text("text")), .init("value", .text(query))]) },
                focus: { NativeControlFocus.clearOtherWindows(except: anchor.view?.window); focus(); return true },
                focused: {
                    NativeControlFocus.isTextFocus(focused(), field: anchor.view,
                        in: NativeControlFocus.window(identified: "softmax.command_palette"))
                },
                focusSettles: true,
                failure: model.appControlFailure, invoke: { args in
                    guard case .map(let fields) = args,
                          let value = fields.first(where: { $0.key == "value" }), case .text(let text) = value.value else {
                        throw ControlRegistryFailure.unsupported
                    }
                    query = text
                })
        } else { content }
    }
}

func highlightedMatch(_ text: String, query: String) -> Text {
    var result = Text("")
    var start = text.startIndex
    for range in SearchMatch.ranges(in: text, query: query) {
        result = result + Text(String(text[start..<range.lowerBound]))
            + Text(String(text[range])).bold().underline()
        start = range.upperBound
    }
    return result + Text(String(text[start...]))
}

enum CommandPaletteMetrics {
    static func availableSize(screen: NSScreen? = NSScreen.main) -> CGSize {
        let visible = screen?.visibleFrame.size ?? CGSize(width: 1024, height: 768)
        // Leave room for the native title bar and a margin on every edge.
        return CGSize(width: max(1, visible.width - 40), height: max(1, visible.height - 68))
    }

    static func size(textScale: Double, available: CGSize) -> CGSize {
        let scale = min(1.6, max(1, textScale))
        return CGSize(width: min(460 * scale, available.width), height: min(480 * scale, available.height))
    }
}

struct CommandPaletteView: View {
    let commands: [SoftmaxCommand]
    let dismiss: () -> Void
    @State var query = ""
    /// nil only for design snapshots, which have no registry to register with.
    var model: ShellModel? = nil
    @State private var selected = 0
    @FocusState private var focused: Bool
    @Environment(\.softmaxTextScale) private var textScale
    var availableSize: CGSize = CommandPaletteMetrics.availableSize()
    var sizeChanged: ((CGSize) -> Void)? = nil
    private var paletteSize: CGSize { CommandPaletteMetrics.size(textScale: textScale, available: availableSize) }
    @Environment(\.colorScheme) private var scheme
    private var accent: Color { scheme == .dark ? SoftmaxDesignTokens.Dark.accent : SoftmaxDesignTokens.Light.accent }
    private var matches: [SoftmaxCommand] {
        SoftmaxCommand.matching(query, in: commands)
    }
    private func open(_ command: SoftmaxCommand) { dismiss(); command.action() }
    private func revealSelection(using proxy: ScrollViewProxy) {
        guard matches.indices.contains(selected) else { return }
        // Immediate minimal scrolling keeps keyboard navigation usable with Reduce Motion too.
        var transaction = Transaction(animation: nil)
        transaction.disablesAnimations = true
        withTransaction(transaction) { proxy.scrollTo(matches[selected].id) }
    }
    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            TextField("Search commands and settings", text: $query)
                .modifier(SoftmaxSearchFieldFrame())
                .accessibilityLabel("Search commands and settings").focused($focused)
                .onChange(of: query) { _ in selected = 0 }
                .modifier(PaletteSearchRegistration(model: model, query: $query, focused: { focused }, focus: { focused = true }))
                .onSubmit { if matches.indices.contains(selected) { open(matches[selected]) } }
                // A focused TextField consumes arrow keys before onMoveCommand sees them.
                .onKeyPress(.downArrow) { selected = min(selected + 1, max(0, matches.count - 1)); return .handled }
                .onKeyPress(.upArrow) { selected = max(0, selected - 1); return .handled }
            Text("\(matches.count) results · ↑ ↓ select · Return open · Esc cancel")
                .softmaxFont(SoftmaxDesignTokens.fontCaption)
                .fixedSize(horizontal: false, vertical: true)
            ScrollViewReader { proxy in
                ScrollView {
                    VStack(alignment: .leading, spacing: 4) {
                        ForEach(Array(matches.enumerated()), id: \.element.id) { index, command in
                            PaletteRow(command: command, model: model, action: { open(command) }) {
                                highlightedMatch(command.title, query: query)
                                    .fixedSize(horizontal: false, vertical: true)
                                    .frame(maxWidth: .infinity, alignment: .leading).padding(8)
                                    .background(index == selected ? accent.opacity(0.14) : .clear, in: RoundedRectangle(cornerRadius: 6))
                                    .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(index == selected ? accent : .clear, lineWidth: 2))
                            }
                                .accessibilityAddTraits(index == selected ? .isSelected : [])
                                .id(command.id)
                        }
                        if matches.isEmpty { Text("No matching commands or settings") }
                    }
                }
                .onChange(of: selected) { _ in revealSelection(using: proxy) }
                .onChange(of: matches.map(\.id)) { _ in revealSelection(using: proxy) }
            }
        }.padding(20)
            .frame(width: paletteSize.width, height: paletteSize.height)
            .modifier(SoftmaxTheme()).onAppear {
                sizeChanged?(paletteSize)
                DispatchQueue.main.async { focused = true }
            }
            .onChange(of: paletteSize) { sizeChanged?($0) }
            .onExitCommand(perform: dismiss)
    }
}

@MainActor final class CommandPaletteController: NSObject, NSWindowDelegate {
    var onChange: (() -> Void)?
    private var panel: NSPanel?
    private var hosting: NSView?
    private weak var previous: NSWindow?
    func show(commands: [SoftmaxCommand], model: ShellModel) {
        if let panel, panel.isVisible {
            NSApp.activate(ignoringOtherApps: true)
            panel.makeKeyAndOrderFront(nil)
            return
        }
        // Hidden-on-deactivate is not closed. Retire it before creating a fresh
        // host (and fresh search state), rather than orphaning a second panel.
        dismiss(restoringPrevious: false)
        previous = NSApp.keyWindow
        let screen = previous?.screen ?? NSScreen.main
        let storedScale = UserDefaults.standard.object(forKey: "textScale") as? Double ?? 1
        let size = CommandPaletteMetrics.size(textScale: storedScale,
                                             available: CommandPaletteMetrics.availableSize(screen: screen))
        let panel = NSPanel(contentRect: NSRect(origin: .zero, size: size),
                            styleMask: [.titled, .closable], backing: .buffered, defer: false)
        panel.title = "Softmax Commands"; panel.isReleasedWhenClosed = false
        panel.identifier = NSUserInterfaceItemIdentifier("softmax.command_palette")
        panel.delegate = self
        let hosting = NSHostingView(rootView: SoftmaxWindowRoot {
            CommandPaletteView(commands: commands, dismiss: { [weak self] in self?.close() }, model: model,
                availableSize: CommandPaletteMetrics.availableSize(screen: screen),
                sizeChanged: { [weak panel] size in
                    guard let panel else { return }
                    panel.setContentSize(size)
                    if let visible = panel.screen?.visibleFrame ?? screen?.visibleFrame {
                        var frame = panel.frame
                        frame.origin.x = min(max(frame.minX, visible.minX), visible.maxX - frame.width)
                        frame.origin.y = min(max(frame.minY, visible.minY), visible.maxY - frame.height)
                        panel.setFrame(frame, display: true)
                    }
                })
        })
        hosting.sizingOptions = []
        panel.contentView = hosting
        SoftmaxWindowExclusionRegistry.shared.register(panel)
        self.panel = panel; self.hosting = hosting
        panel.center(); NSApp.activate(ignoringOtherApps: true); panel.makeKeyAndOrderFront(nil)
        onChange?()
    }
    /// Escape/cancel returns to the Softmax window that opened the palette.
    /// Command actions run after this synchronous close and can focus their target.
    func close() { dismiss(restoringPrevious: true) }

    private func dismiss(restoringPrevious: Bool) {
        guard let closing = panel else { return }
        let returnTo = restoringPrevious ? previous : nil
        previous = nil
        // Clear ownership before close: resign-key and will-close can reenter.
        panel = nil
        hosting = nil
        closing.delegate = nil
        SoftmaxWindowExclusionRegistry.shared.unregister(closing)
        closing.close()
        closing.contentView = nil
        returnTo?.makeKeyAndOrderFront(nil)
        onChange?()
    }

    func windowDidResignKey(_ notification: Notification) {
        guard let window = notification.object as? NSWindow, window === panel else { return }
        // Click-away must not steal key status back from the clicked window.
        dismiss(restoringPrevious: false)
    }

    func windowWillClose(_ notification: Notification) {
        guard let closing = notification.object as? NSPanel, closing === panel else { return }
        let returnTo = previous
        previous = nil
        panel = nil
        hosting = nil
        closing.delegate = nil
        SoftmaxWindowExclusionRegistry.shared.unregister(closing)
        // Native close is already in progress. Unmount after AppKit commits it;
        // never let this callback affect a successor host with the same IDs.
        Task { @MainActor in closing.contentView = nil }
        returnTo?.makeKeyAndOrderFront(nil)
        onChange?()
    }
}
