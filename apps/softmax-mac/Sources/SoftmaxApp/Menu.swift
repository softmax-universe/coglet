import AppKit
import CogletTypes
import Combine
import SoftmaxCore
import SoftmaxAppSurface

/// Activity wins over orthogonal availability. No connection is inferred from a UI setting.
enum MenuPresentation: String, CaseIterable {
    case idle, listening, thinking, speaking, offline, update, error
    static func resolve(activity: AppState, hasError: Bool, hubConnected: Bool, updateAvailable: Bool) -> Self {
        switch activity {
        case .listening: return .listening
        case .speaking: return .speaking
        case .thinking: return .thinking
        case .error: return .error
        default: break
        }
        if hasError { return .error }
        if !hubConnected { return .offline }
        return updateAvailable ? .update : .idle
    }
    var label: String {
        switch self {
        case .idle: "Ready"
        case .listening: "Listening"
        case .thinking: "Thinking"
        case .speaking: "Speaking"
        case .offline: "Hub disconnected"
        case .update: "Update available"
        case .error: "Needs attention"
        }
    }
}

/// Only required push-to-talk permissions participate; optional screen/automation
/// opt-ins must not leave a permanent warning in an otherwise healthy menu.
enum MenuAction: Equatable {
    case attention, permissions, update

    static func resolve(needsAttention: Bool, permissionsNeeded: Bool, updateAvailable: Bool) -> Self? {
        if needsAttention { return .attention }
        if permissionsNeeded { return .permissions }
        return updateAvailable ? .update : nil
    }

    var controlID: String {
        switch self {
        case .attention: "menu.needs_attention"
        case .permissions: "menu.permissions"
        case .update: "menu.check_updates"
        }
    }
}

@MainActor
final class SoftmaxStatusMenu: NSObject, NSMenuDelegate {
    private struct Command {
        let item: NSMenuItem
        let registryLabel: String
        let sensitive: Bool
        let perform: () -> Void
        let invoke: (CBORValue) throws -> Void
        let invokeAsync: ControlRegistry.AsyncInvocation?
    }

    private let model: ShellModel
    private let dismissOverlay: () -> Void
    private static let statusAutosaveName = "SoftmaxStatus"
    private static let positionKey = "NSStatusItem Preferred Position \(statusAutosaveName)"
    let statusItem: NSStatusItem
    private let menu = NSMenu()
    private var commands: [Command] = []
    private var mounts: [ControlRegistry.Mount] = []
    private var statusObservation: AnyCancellable?
    private var animation: Timer?
    private var presentation: MenuPresentation?
    private var iconName: String?
    private var overlayItem: NSMenuItem?
    private var snapshotPresentation: MenuPresentation?
    /// What the open menu's Show/Hide title promises, even if a reply brings Babybear up meanwhile.
    private var titleHidesBabybear = false

    init(model: ShellModel, summonCoglet: @escaping () -> Void,
         settings: @escaping () -> Void, about: @escaping () -> Void, quit: @escaping () -> Void,
         searchCommands: @escaping () -> Void, dismissOverlay: @escaping () -> Void,
         openConsole: @escaping () -> Void = {}, hideFace: @escaping () -> Void = {},
         defaults: UserDefaults = .standard, typeToBabybear: @escaping () -> Void = {}) {
        self.model = model
        self.dismissOverlay = dismissOverlay
        // Seed before AppKit creates the item, but preserve subsequent Command-drag placement.
        if !model.testing && defaults.object(forKey: Self.positionKey) == nil {
            defaults.set(0, forKey: Self.positionKey)
        }
        statusItem = NSStatusBar.system.statusItem(withLength: NSStatusItem.squareLength)
        super.init()
        statusItem.autosaveName = Self.statusAutosaveName
        statusItem.isVisible = true
        menu.delegate = self
        menu.autoenablesItems = false

        let checkUpdates: @MainActor (ControlRegistry.EffectContext?) async throws -> Void = { context in
            try await model.updates.checkForUpdates(context: context)
        }
        add("Needs Attention — Open Settings…", id: "menu.needs_attention") {
            model.routeToAttention()
            settings()
        }
        add("Permissions Needed…", id: "menu.permissions") {
            model.selectedTab = .permissions
            settings()
        }
        add("Update Available…", id: "menu.check_updates", sensitive: true,
            adapterSynchronous: false,
            invokeAsync: { _, context in try await checkUpdates(context) }) {
                model.updates.showAvailableUpdate()
            }
        add(BabybearCommand.title(visible: false), id: "menu.summon_coglet") { [weak self] in
            if self?.titleHidesBabybear == true { hideFace() } else { summonCoglet() }
        }
        add("Stop Hands-Free", id: "menu.stop_hands_free", action: model.stopHandsFree)
        add("Type to Babybear", id: "menu.type_to_babybear", action: typeToBabybear)
        add("Sign in with Softmax…", id: "menu.cogent_sign_in", sensitive: true,
            adapterSynchronous: false) { model.cogentConnection.signIn() }
        add("Commands…", id: "menu.commands", key: "k", registryLabel: "Commands… ⌘K", action: searchCommands)
        add("Console…", id: "menu.console", action: openConsole)
        add("Settings…", id: "menu.settings", key: ",", action: settings)
        add("About Softmax", id: "menu.about", action: about)
        add("Quit Softmax", id: "menu.quit", key: "q", sensitive: true, adapterSynchronous: false, action: quit)

        let dismiss = NSMenuItem(title: "Dismiss Overlay", action: #selector(dismissOverlayItem), keyEquivalent: "\u{1b}")
        dismiss.target = self
        dismiss.keyEquivalentModifierMask = []
        Self.identify(dismiss, as: "menu.native.dismiss_overlay")
        overlayItem = dismiss
        menuNeedsUpdate(menu)
        statusItem.menu = menu

        statusObservation = model.objectWillChange.merge(with: model.updates.objectWillChange, model.runtime.objectWillChange)
            .receive(on: RunLoop.main)
            .sink { [weak self] in self?.refreshStatus() }
        refreshStatus()
    }

    private func add(_ title: String, id: String, key: String = "", registryLabel: String? = nil, sensitive: Bool = false,
                     adapterSynchronous: Bool = true, enabled: Bool = true,
                     invokeAsync: ControlRegistry.AsyncInvocation? = nil, action: @escaping () -> Void) {
        let item = NSMenuItem(title: title, action: #selector(selectItem(_:)), keyEquivalent: key)
        item.target = self
        Self.identify(item, as: id)
        item.isEnabled = enabled
        commands.append(Command(item: item, registryLabel: registryLabel ?? title, sensitive: sensitive, perform: action, invoke: { [weak self] _ in
            guard adapterSynchronous else { throw ControlRegistryFailure.unsupported }
            guard let self else { throw ControlRegistryFailure.unavailable }
            self.menu.cancelTracking()
            action()
        }, invokeAsync: invokeAsync))
    }

    func menuNeedsUpdate(_ menu: NSMenu) {
        guard !model.menuBarOpen else { return }
        menu.removeAllItems()
        // A snapshot has a fixed state and so the fixed titles.
        let attention = snapshotPresentation == nil ? model.settingsAttentions.first(where: \.urgent) : nil
        let action = MenuAction.resolve(
            // Permissions keep their own item.
            needsAttention: snapshotPresentation == .error || model.runtime.state == .error || model.attentionMessage != nil
                || (attention != nil && attention?.tab != .permissions),
            permissionsNeeded: snapshotPresentation == nil && !model.permissions.canUseGlobalPushToTalk,
            updateAvailable: snapshotPresentation == .update || (model.updates.enabled && model.updates.updateAvailable))
        for command in commands {
            guard let id = command.item.identifier?.rawValue else { continue }
            if ["menu.needs_attention", "menu.permissions", "menu.check_updates"].contains(id), id != action?.controlID { continue }
            if ["menu.commands", "menu.quit"].contains(id) { addSeparator(id) }
            if id == "menu.stop_hands_free", !model.handsFree { continue }
            if id == "menu.cogent_sign_in", !model.cogentConnection.offersSignIn { continue }
            if id == "menu.needs_attention" {
                command.item.title = attention?.menuTitle ?? "Needs Attention — Open Settings…"
            }
            if id == "menu.permissions" {
                command.item.title = attention.flatMap { $0.tab == .permissions ? $0.menuTitle : nil } ?? "Permissions Needed…"
            }
            if id == "menu.summon_coglet" {
                titleHidesBabybear = model.faceHost.visible
                command.item.title = BabybearCommand.title(visible: titleHidesBabybear)
            }
            menu.addItem(command.item)
            if id == action?.controlID { addSeparator("action") }
            if id == "menu.summon_coglet", model.overlayVisible || model.annotationsVisible, let overlayItem { menu.addItem(overlayItem) }
        }
    }

    // The isolated snapshot launch tracks this same menu with a fixed state.
    func withSnapshotMenu<T>(state: MenuPresentation, appearance: NSAppearance,
                             render: (NSMenu) throws -> T) rethrows -> T {
        let previousAppearance = menu.appearance
        snapshotPresentation = state
        menu.appearance = appearance
        defer {
            menu.cancelTracking()
            menu.appearance = previousAppearance
            snapshotPresentation = nil
        }
        return try render(menu)
    }

    func removeSnapshotStatusItem() {
        animation?.invalidate()
        NSStatusBar.system.removeStatusItem(statusItem)
    }

    private func addSeparator(_ group: String) {
        let separator = NSMenuItem.separator()
        Self.identify(separator, as: "menu.separator." + group)
        menu.addItem(separator)
    }

    static func identify(_ item: NSMenuItem, as id: String) {
        item.identifier = NSUserInterfaceItemIdentifier(id)
        // Match the native CogletMenuButton's runtime-checked AX setter.
        let setter = NSSelectorFromString("setAccessibilityIdentifier:")
        if item.responds(to: setter) { _ = item.perform(setter, with: id) }
    }

    func menuWillOpen(_ menu: NSMenu) {
        guard !model.menuBarOpen else { return }
        for command in commands where command.item.menu === menu {
            let item = command.item
            guard let id = item.identifier?.rawValue else { continue }
            do {
                mounts.append(try model.appControls.mount(id: id, window: "menu_bar", route: "menu",
                    role: "button", label: ["menu.summon_coglet", "menu.needs_attention", "menu.permissions"].contains(id) ? item.title : command.registryLabel, sensitive: command.sensitive, verbs: ["press"],
                    value: { .map([.init("kind", .text("none"))]) },
                    enabled: { item.isEnabled }, visible: { [weak self] in
                        guard let self else { return false }
                        return self.model.menuBarOpen && item.menu === self.menu && !item.isHidden
                    }, invokeAsync: command.invokeAsync, invoke: command.invoke))
            } catch let failure as ControlRegistryFailure {
                model.appControlFailure(failure)
            } catch {
                model.appControlFailure(.invalidRegistration)
            }
        }
        model.menuBarOpen = true
    }

    func menuDidClose(_ menu: NSMenu) {
        #if DEBUG || SOFTMAX_TEST_HOST
        highlightedID = nil
        #endif
        for mount in mounts {
            do { try model.appControls.unmount(mount) }
            catch { model.appControlFailure(.invalidRegistration) }
        }
        mounts.removeAll()
        model.menuBarOpen = false
    }

    // DEBUG: SoftmaxStatusMenuTests load the Debug shipping app, not the proof
    // host. Release compiles none of this.
    #if DEBUG || SOFTMAX_TEST_HOST
    // Observe AppKit's tracking notification rather than polling highlightedItem:
    // pointer tracking can report a highlight through the delegate while that
    // property is nil. Never infer a highlight from the pointer or registry.
    private(set) var highlightedID: String?

    func menu(_ menu: NSMenu, willHighlight item: NSMenuItem?) {
        guard menu === self.menu else { return }
        highlightedID = item?.identifier?.rawValue
    }
    #endif

    // Native unit tests inspect the same menu used for production tracking.
    var testMenu: NSMenu { menu }

    @objc private func selectItem(_ item: NSMenuItem) {
        guard item.isEnabled, let command = commands.first(where: { $0.item === item }) else { return }
        afterTracking(command.perform)
    }

    @objc private func dismissOverlayItem() {
        afterTracking(dismissOverlay)
    }

    // Window creation and modal Quit run after AppKit has ended menu tracking.
    private func afterTracking(_ action: @escaping () -> Void) {
        // Menu actions are main-actor closures supplied by the owner; hop is explicit.
        nonisolated(unsafe) let action = action
        RunLoop.main.perform(inModes: [.default]) { MainActor.assumeIsolated { action() } }
    }

    private func refreshStatus() {
        guard let button = statusItem.button else { return }
        let state = model.menuPresentation
        let label = "Softmax, \(state.label), \(model.hubStatus)" + (model.handsFreeLive ? ", microphone live — talk shortcut to mute" : "")
        if button.toolTip != label {
            button.setAccessibilityTitle(label)
            button.setAccessibilityLabel(label)
            button.toolTip = label
        }
        if model.handsFreeLive {
            animation?.invalidate(); animation = nil; presentation = nil
            // The override replaces the cached asset even if activity stays Ready.
            iconName = nil
            button.image = NSImage(systemSymbolName: "mic.fill", accessibilityDescription: "Microphone live")
            return
        }
        guard presentation != state else { return }
        presentation = state
        animation?.invalidate()
        animation = nil
        let animated = state == .listening || state == .speaking
        updateImage(frame: animated ? 0 : nil)
        if animated {
            let interval = Double(SoftmaxDesignTokens.motionMenuFrameMs) / 1000
            let timer = Timer(timeInterval: interval, repeats: true) { [weak self] _ in
                MainActor.assumeIsolated {
                    let frame = Int(Date.timeIntervalSinceReferenceDate / interval) % 4
                    self?.updateImage(frame: frame)
                }
            }
            RunLoop.main.add(timer, forMode: .default)
            animation = timer
        }
    }

    private func updateImage(frame: Int?) {
        guard let presentation else { return }
        let reduceMotion = NSWorkspace.shared.accessibilityDisplayShouldReduceMotion
        let suffix = reduceMotion ? "" : frame.map { "-\($0)" } ?? ""
        let name = "menu-\(presentation.rawValue)\(suffix)"
        guard name != iconName, let image = NSImage(named: NSImage.Name(name))?.copy() as? NSImage else { return }
        image.isTemplate = true
        image.size = NSSize(width: 18, height: 18)
        statusItem.button?.image = image
        iconName = name
    }
}

extension ShellModel {
    var menuPresentation: MenuPresentation {
        MenuPresentation.resolve(activity: state, hasError: attentionMessage != nil || runtime.state == .error, hubConnected: hubConnection?.state == .connected, updateAvailable: updates.updateAvailable)
    }
}

/// Keep the accessory app's menu scoped to the active text editor, not the
/// window's unrelated undo history. Key equivalents still reach the draft first.
@MainActor
private final class TextUndoActions: NSObject, NSMenuItemValidation {
    static let shared = TextUndoActions()

    private var manager: UndoManager? {
        guard let editor = NSApp.keyWindow?.firstResponder as? NSTextView,
              editor.isEditable else { return nil }
        return editor.undoManager
    }

    @objc func undo(_ sender: Any?) { manager?.undo() }
    @objc func redo(_ sender: Any?) { manager?.redo() }

    func validateMenuItem(_ menuItem: NSMenuItem) -> Bool {
        menuItem.action == #selector(redo(_:)) ? manager?.canRedo == true : manager?.canUndo == true
    }
}

extension NSTextView {
    /// The key monitor's Command-Z: undo in this editor's own history, which
    /// need not be the window's.
    @objc fileprivate func softmaxUndoText(_ sender: Any?) { undoManager?.undo() }
}

/// Menu validation can disable Undo without making AppKit pass its shortcut
/// through. Gate key matching itself: menuNeedsUpdate is not called reliably
/// when AppKit searches a submenu for a key equivalent.
@MainActor
private final class TextEditMenu: NSMenu {
    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        if event.charactersIgnoringModifiers?.lowercased() == "z",
           event.modifierFlags.contains(.command) {
            let isEditing = MainActor.assumeIsolated {
                (NSApp.keyWindow?.firstResponder as? NSTextView)?.isEditable == true
            }
            guard isEditing else { return false }
        }
        return super.performKeyEquivalent(with: event)
    }
}

@MainActor enum EditMenu {
    static func action(_ key: String) -> Selector? {
        switch key {
        // The draft already owns its key equivalents; let its editor see them.
        case "z" where NSApp.keyWindow?.firstResponder is ConversationDraftEditor.DraftTextView: nil
        case "z" where (NSApp.keyWindow?.firstResponder as? NSTextView)?.isEditable == true:
            #selector(NSTextView.softmaxUndoText(_:))
        case "x": #selector(NSText.cut(_:))
        case "c": #selector(NSText.copy(_:))
        case "v": #selector(NSText.paste(_:))
        case "a": #selector(NSText.selectAll(_:))
        default: nil
        }
    }

    static func item() -> NSMenuItem {
        let menu = TextEditMenu(title: "Edit")
        for (title, selector, key, modifiers) in [
            ("Undo", #selector(TextUndoActions.undo(_:)), "z", NSEvent.ModifierFlags.command),
            ("Redo", #selector(TextUndoActions.redo(_:)), "Z", [.command, .shift])
        ] {
            let item = NSMenuItem(title: title, action: selector, keyEquivalent: key)
            item.keyEquivalentModifierMask = modifiers
            item.target = TextUndoActions.shared
            menu.addItem(item)
        }
        menu.addItem(.separator())
        for (title, key) in [("Cut", "x"), ("Copy", "c"), ("Paste", "v"), ("Select All", "a")] {
            menu.addItem(NSMenuItem(title: title, action: action(key), keyEquivalent: key))
        }
        let item = NSMenuItem(title: "Edit", action: nil, keyEquivalent: "")
        item.submenu = menu
        return item
    }
}
