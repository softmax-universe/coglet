import CogletTypes
import ApplicationServices
import SwiftUI
import AppKit
import AVFoundation
import CoreGraphics
import ServiceManagement
import SoftmaxCore
import FaceMac
import BabybearFace
import Combine
import SoftmaxRuntime
import SoftmaxAppSurface
/// Process entry. Registers app defaults before SwiftUI creates NSApplication
/// or the delegate, then hands control to the SwiftUI app.
@main
enum SoftmaxEntry {
    @MainActor static func main() {
        // macOS 26 AppKit AutoFill heuristics start a per-app
        // SafariPlatformSupport.Helper on text input. Every native failure of
        // testSettingsFocusedSearchArrowNavigation lost the first Down while
        // that helper was starting (XCTest synthesis stalled ~5 s). Softmax has
        // no account login; its only secure fields hold pairing secrets that are
        // pasted or imported, so system AutoFill suggestions are unwanted.
        // NSAutoFillHeuristicsEnabled is an undocumented AppKit default: the
        // registration domain keeps user/argument overrides possible, and
        // testSettingsSearchDoesNotStartAutoFillHelper goes red if it stops working.
        UserDefaults.standard.register(defaults: ["NSAutoFillHeuristicsEnabled": false])
        SoftmaxApp.main()
    }
}

struct SoftmaxApp: App {
    @NSApplicationDelegateAdaptor(AppDelegate.self) private var delegate

    var body: some Scene {
        // AppDelegate owns the accessory's status item and all product windows.
        Settings { EmptyView() }.commandsRemoved()
    }
}

@MainActor
final class AppDelegate: NSObject, NSApplicationDelegate, NSWindowDelegate {
    let model: ShellModel
    // Shared by native reopen and the menu item; replaceable in delegate tests
    // so routing can be exercised without presenting windows or starting audio.
    lazy var summonCoglet: () -> Void = { [weak self] in self?.showConversation() }
    override init() {
        model = ShellModel()
        super.init()
        observeDisplayWindows()
    }
    init(model: ShellModel) {
        self.model = model
        super.init()
        observeDisplayWindows()
    }
    private func observeDisplayWindows() { model.displaySurfaceHost.onWindowsChanged = { [weak self] in self?.updateActivationPolicy(activating: false) } } // the host activates on open; a close must not take focus
    var activatesWindowsDuringTesting = false // opt in without starting production services
    private var policyAwaitsUnhide = false
    lazy var activateApp: () -> Void = { NSApp.activate(ignoringOtherApps: true) } // replaceable in tests
    private var settingsWindow: NSWindow?
    private var onboardingWindow: NSWindow?
    private var aboutWindow: NSWindow?
    private var consoleController: ConsoleWindowController?
    private var nativeWindowControls: [String: NativeWindowControlRegistration] = [:]
    private lazy var face = makeFace()
    private let talkHUD = TalkHUD()
    private var wasListening = false
    private lazy var orbOverlay = OrbOverlay(model: model)
    private lazy var updateBubbles = DomainUpdateBubblesOverlay(model: model)
    private lazy var replyBubble = ReplyBubbleOverlay(presenter: model.replies.presenter,
        isSpeaking: { [weak model] in model?.faceHost.speech.active == true })
    private var replyShowing = false
    private var orbSubscription: AnyCancellable?
    private var pendingUpdatesSubscription: AnyCancellable?
    private var latestPendingDomainUpdates: [HubPendingDomainUpdate] = []
    private var appContextSubscription: AnyCancellable?
    private var latestAppContext = CompanionAppContext()
    private var previousUnreadUpdatesTotal = 0
    private let commands = CommandPaletteController()
    private var commandMonitor: Any?
    private var statusMenu: SoftmaxStatusMenu?
    private let browserSurfaceOwner = BrowserSurfaceOwner()
    #if SOFTMAX_TEST_HOST
    private var catalogProbeTask: Task<Void, Never>?
    private var catalogProbeTimer: Timer?
    private var lastCatalogProbeRequest: String?
    private var catalogSignOutFixture: CatalogSignOutFixture?
    private var wireProof: AppSurfaceWireProof?
    #endif

    private var didLaunch = false
    private var openConnectionsAfterLaunch = false
    func applicationDidFinishLaunching(_ notification: Notification) {
        defer {
            didLaunch = true
            if openConnectionsAfterLaunch { revealConnections() }
        }
        installAppSurface()
        installBrowserSurface()
        model.pairOrResumeBrowsers()
        #if SOFTMAX_TEST_HOST
        startCatalogProbe()
        #endif
        let arguments = ProcessInfo.processInfo.arguments
        if model.testing, let index = arguments.firstIndex(of: "--design-snapshots"), arguments.count > index + 1 {
            do { try DesignSnapshots.run(to: arguments[index + 1]); exit(0) }
            catch { print("Native snapshot render failed: \(error)"); exit(1) }
        }
        if model.testing && arguments.contains("--contrast-calibration") {
            let probe = NSWindow(contentRect: NSRect(x: 100, y: 100, width: 760, height: 620), styleMask: [.titled, .closable], backing: .buffered, defer: false)
            probe.title = "Contrast calibration"
            probe.isReleasedWhenClosed = false
            probe.contentView = NSHostingView(rootView: ContrastCalibrationView(
                scheme: UserDefaults.standard.string(forKey: "appearance") == "Dark" ? .dark : .light))
            settingsWindow = probe
            NSApp.activate(ignoringOtherApps: true)
            probe.makeKeyAndOrderFront(nil)
            return
        }
        #if SOFTMAX_TEST_HOST
        if model.testing && arguments.contains("--runtime-lifecycle-proof-directory") {
            startRuntimeLifecycleProof()
            return
        }
        #endif
        NSApp.setActivationPolicy(.accessory)
        statusMenu = SoftmaxStatusMenu(model: model, summonCoglet: { [weak self] in self?.summonCoglet() },
            settings: { [weak self] in self?.showSettings() }, about: { [weak self] in self?.showAbout() },
            quit: { [weak self] in self?.quit() }, searchCommands: { [weak self] in self?.showCommands() },
            dismissOverlay: { [weak self] in self?.dismissOverlay() },
            openConsole: { [weak self] in self?.showConsole() }, hideFace: { [weak self] in self?.face.hide() })
        commandMonitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] event in
            guard let self, !self.model.menuBarOpen else { return event }
            #if SOFTMAX_TEST_HOST
            SettingsArrowCapture.record(.arrival) {
                .init(selected: self.model.selectedTab, keyCode: event.keyCode, eventTime: event.timestamp)
            }
            if event.keyCode == 53 { SettingsArrowCapture.exportBeforeEscape() }
            #endif
            let modifiers = event.modifierFlags.intersection([.command, .control, .option, .shift])
            if modifiers == .command, let key = event.charactersIgnoringModifiers?.lowercased() {
                if key == "k" { self.showCommands(); return nil }
                if key == "q" { self.quit(); return nil }
                if key == "," { self.showSettings(); return nil }
                // Editing must work without an Edit menu, which an accessory app may not have.
                if NSApp.keyWindow?.firstResponder is NSText, let edit = EditMenu.action(key),
                   NSApp.sendAction(edit, to: nil, from: nil) { return nil }
            }
            // Type-ahead belongs only to the key Settings window and must never
            // steal input from an editor or observe another application's keys.
            guard self.settingsWindow?.isKeyWindow == true,
                  !(self.settingsWindow?.firstResponder is NSTextView),
                  modifiers.isEmpty || modifiers == .shift,
                  let characters = event.characters, !characters.isEmpty,
                  characters == "/" || characters.allSatisfy({ $0.isLetter || $0.isNumber }) else { return event }
            NotificationCenter.default.post(name: .softmaxFilterInput, object: characters == "/" ? "" : characters)
            return nil
        }
        orbSubscription = model.$orbEnabled.removeDuplicates().sink { [weak self] enabled in
            self?.orbOverlay.setVisible(enabled)
            if self?.orbSubscription != nil { Task { @MainActor [weak self] in self?.placeBabybear() } }
            self?.syncUpdateBubbles()
            self?.invalidateAppControlSnapshots()
        }
        installPendingDomainUpdatesSubscription()
        model.onTalkWillStart = { [weak self] in
            guard let self else { return }
            // A live microphone must be seen: Babybear and the talk HUD hide with the app.
            if NSApp.isHidden { NSApp.unhideWithoutActivation() }
            // Frame 0 must render `.listening`, not `.idle`, even while the cold
            // first-press audio engine start blocks the main thread.
            model.faceHost.primeListening()
            if !model.orbEnabled { showFace() }
            // Commit the panel to the window server now; audio start may block.
            CATransaction.flush()
        }
        model.onProactiveFaceActivity = { [weak self] in
            if let self, !self.model.testing, !self.model.orbEnabled { self.showFace() }
        }
        model.replies.presenter.onChange = { [weak self] in self?.replyChanged() }
        model.onTalkChange = { [weak self] in
            guard let self else { return }
            let listening = model.talkState == .listening
            if !model.orbEnabled && ((listening && !wasListening) || (!model.testing && model.talkState == .speaking && !model.faceHost.visible)) { showFace() }
            // Babybear owns voice presentation. PTT must never open the text
            // drawer or a second listening window, even for a brief key press.
            model.faceHost.updateFromShell()
            talkHUD.update(model: model, faceVisible: model.faceHost.visible || model.orbEnabled)
            wasListening = listening
            invalidateAppControlSnapshots()
        }
        model.configureExternalAdapters()
        model.configureDisplaySurfaces()
        model.configureHub()
        model.routePermissions = { [weak self] in self?.showSettings(tab: .permissions) }
        model.routeConnections = { [weak self] in self?.showSettings(tab: .connections) }
        if !model.headlessRoomHost {
            restorePermissionSetup()
            if model.state == .onboarding { showOnboarding() }
            else {
                model.configureTalk()
                Task { @MainActor [weak self] in await self?.model.recoverPermissionsOnLaunch() }
            }
            if ProcessInfo.processInfo.arguments.contains("--show-face") { showFace() }
            if !model.testing { prewarmFace() }
            placeBabybear()
        }
        #if SOFTMAX_TEST_HOST
        startWireProof()
        #endif
    }

    #if SOFTMAX_TEST_HOST
    /// Disposable process regression only. Uses the real RuntimeHost and actual
    /// AppDelegate termination callbacks, without microphone, Hub or TCC work.
    private func startRuntimeLifecycleProof() {
        catalogProbeTask = Task { @MainActor [self] in
            await model.runtime.start()
            let state: [String: Any] = ["state": model.runtime.state.rawValue,
                "unclean": model.runtime.errorMessage?.contains("Unclean surface restart") == true]
            do {
                try JSONSerialization.data(withJSONObject: state).write(
                    to: model.runtime.directory.appendingPathComponent("lifecycle-state.json"), options: .atomic)
            } catch { exit(2) }
            while !Task.isCancelled {
                if FileManager.default.fileExists(atPath: model.runtime.directory.appendingPathComponent("terminate").path) {
                    requestApplicationTermination() // ordinary AppKit, NOT custom quit()
                    return
                }
                do { try await Task.sleep(for: .milliseconds(20)) } catch { return }
            }
        }
    }
    #endif

    func applicationDidBecomeActive(_ notification: Notification) {
        guard !model.runtime.isTerminating, !model.headlessRoomHost else { return }
        model.refreshPermissions()
        model.pairOrResumeBrowsers() // a browser may have been installed since launch
        model.realtimeVoice?.activity()
        if !model.testing && model.machine.state != .onboarding && model.permissions.canUseGlobalPushToTalk {
            model.ptt.start()
        }
    }
    /// Logout, restart, Apple-Event quit and installer quit reach here, not `quit()`.
    /// Close the runtime surface (ledger) before AppKit proceeds; crash/kill still fail closed.
    /// Sparkle 2.10.1 "Install and Relaunch": its out-of-process progress agent calls
    /// `NSRunningApplication.terminate` (kAEQuitApplication, possibly resent), never a
    /// signal, and relaunches only after this process has exited. The clean handoff is
    /// therefore decided by the OLD (terminating) build; requalify on a Sparkle upgrade.
    private lazy var runtimeTermination = RuntimeTerminationCoordinator(
        host: model.runtime,
        quiesce: { [weak self] in self?.model.realtimeVoice?.close(); self?.model.ptt.shutdown(); self?.model.killBrowserIfInitialized() },
        finish: { NSApp.reply(toApplicationShouldTerminate: true) })
    private lazy var updateTermination = {
        let deferral = UpdateAudioDeferral()
        deferral.audioIsActive = { [weak self] in self?.model.updates.installationIsHeld == true }
        return deferral
    }()

    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        // The installer requests termination asynchronously. A new turn
        // can start between the Sparkle continuation and AppKit receiving quit.
        if let token = model.updates.installationToken, updateTermination.postponeIfActive({ [weak self] in
            guard let self, self.model.updates.installationToken == token else {
                NSApp.reply(toApplicationShouldTerminate: false)
                return
            }
            if self.terminateRuntime() == .terminateNow { NSApp.reply(toApplicationShouldTerminate: true) }
        }) {
            return .terminateLater
        }
        return terminateRuntime()
    }

    private func terminateRuntime() -> NSApplication.TerminateReply {
        model.mcpSettings.shutdown()
        return runtimeTermination.request() == .terminateNow ? .terminateNow : .terminateLater
    }
    func applicationWillTerminate(_ notification: Notification) {
        model.adapterHostSupervisor?.stopAll(); model.plugins.deactivateAll()
        model.mcpSettings.shutdown()
        model.runtime.beginTermination()
        browserSurfaceOwner.detach()
        model.runtime.finishTermination()
        #if SOFTMAX_TEST_HOST
        wireProof?.stop()
        catalogProbeTimer?.invalidate()
        #endif
        if let commandMonitor { NSEvent.removeMonitor(commandMonitor) }
        model.realtimeVoice?.close()
        model.hubConnection?.stop()
        model.computerBridge?.stop()
        model.localHubSupervisor?.stop()
        model.foregroundObserver.stop()
        model.screenContext.stop()
        model.shutdownOverlayIfInitialized()
        model.shutdownBrowserIfInitialized()
        replyBubble.shutdown(); updateBubbles.shutdown(); face.hide(); model.ptt.shutdown()
    }
    func dismissOverlay() {
        model.overlayAdapter.dismissFromMenu()
    }
    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows flag: Bool) -> Bool {
        resumeOnboarding() // whatever `flag` says: Babybear's own panel may count as a visible window
        if !model.testing && !model.headlessRoomHost && !flag { summonCoglet() }
        return true
    }

    /// The extension's setup page links here. It only reveals the switch.
    func application(_ application: NSApplication, open urls: [URL]) {
        guard !model.headlessRoomHost, urls.contains(where: { BrowserSetupLink.kind($0) != nil }) else { return }
        // On a cold launch AppKit can deliver the link before the app is configured.
        if didLaunch { revealConnections() } else { openConnectionsAfterLaunch = true }
    }
    private func revealConnections() {
        NSApp.activate(ignoringOtherApps: true)
        showSettings(tab: .connections)
    }

    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { false }

    /// Something the user asked for must not open unseen in a hidden app.
    private func unhideForRequest() { if NSApp.isHidden { NSApp.unhide(nil) } }

    func showSettings(tab: SettingsTab? = nil) {
        unhideForRequest()
        // Preserve the unfinished chapter, but never leave it occluded behind Settings.
        do { try nativeWindowControls["onboarding"]?.invalidate() }
        catch { model.appControlFailure(.exhausted) }
        onboardingWindow?.orderOut(nil)
        if let tab { model.selectedTab = tab }
        if settingsWindow == nil {
            settingsWindow = window(title: "Softmax Settings", size: NSSize(width: 760, height: 540),
                                    view: SettingsView(model: model))
            settingsWindow?.identifier = NSUserInterfaceItemIdentifier("softmax.settings")
        }
        settingsWindow?.makeKeyAndOrderFront(nil)
        updateActivationPolicy()
        invalidateAppControlSnapshots()
    }

    func windowDidBecomeKey(_ notification: Notification) {
        guard let window = notification.object as? NSWindow, window === settingsWindow else { return }
        orbOverlay.orderConversationBehind(window)
    }

    func windowWillClose(_ notification: Notification) {
        let closing = notification.object as? NSWindow
        if let closing, closing === settingsWindow, model.state == .onboarding { onboardingWindow?.makeKeyAndOrderFront(nil) }
        Task { @MainActor [weak self, weak closing] in
            guard let self, let closing, !closing.isVisible else { return }
            self.updateActivationPolicy()
            self.invalidateAppControlSnapshots()
        }
    }

    /// Windows closed while Softmax was hidden are settled here.
    func applicationDidUnhide(_ notification: Notification) {
        if policyAwaitsUnhide { updateActivationPolicy(activating: false) }
    }

    func windowDidMiniaturize(_ notification: Notification) { invalidateAppControlSnapshots() }
    func windowDidDeminiaturize(_ notification: Notification) { invalidateAppControlSnapshots() }
    private func resumeOnboarding() { if model.state == .onboarding, let onboardingWindow { onboardingWindow.makeKeyAndOrderFront(nil); updateActivationPolicy(); invalidateAppControlSnapshots() } }
    private func synchronizeNativeWindowControls() throws {
        orbOverlay.synchronizeControls()
        for id in ["settings", "onboarding", "about", "command_palette"] {
            let owner = nativeWindowControls[id] ?? NativeWindowControlRegistration(registry: model.appControls)
            nativeWindowControls[id] = owner
            try owner.synchronize(window: appWindow(id), id: id, route: appRoute(id))
        }
    }

    private func refreshAppSurface() throws {
        try synchronizeNativeWindowControls()
        try model.appControls.refreshNativeState(windows: Self.appWindows, snapshot: appSnapshot())
    }

    private func invalidateAppControlSnapshots() {
        do {
            try synchronizeNativeWindowControls()
            try model.appControls.nativeStateChanged()
            try model.appControls.synchronizeNativeState(windows: Self.appWindows)
        }
        catch { model.appControlFailure(.exhausted) }
    }

    func showOnboarding() {
        onboardingWindow = window(title: "Welcome to Softmax", size: NSSize(width: 620, height: 600),
            view: OnboardingView(model: model, openSettings: { [weak self] in self?.showSettings() },
                finish: { [weak self] in
                    self?.model.finishOnboarding()
                    self?.onboardingWindow?.close()
                    self?.placeBabybear()
                }))
        onboardingWindow?.identifier = NSUserInterfaceItemIdentifier("softmax.onboarding")
        onboardingWindow?.makeKeyAndOrderFront(nil)
        updateActivationPolicy()
        invalidateAppControlSnapshots()
    }

    /// Allocates the hidden face panel and compiles the BearClay Metal shader
    /// once at launch. Never opens the microphone or shows the panel.
    private func prewarmFace() {
        _ = face
        _ = ClayRenderer.shared
    }

    private func placeBabybear() { face.place { [weak self] in self?.showFace() } }

    private func makeFace() -> FacePanelController {
        let face = FacePanelController(shell: model)
        face.onOpenSettings = { [weak self] in self?.showSettings() }
        face.onEscape = { [weak self] in self?.orbOverlay.dismissVisibleBubble() ?? false }
        face.onHide = { [weak self] in self?.orbOverlay.hideChat() }
        face.onOpenConversation = { [weak self] in self?.orbOverlay.toggleHalo() }
        orbOverlay.conversationAnchor = { [weak self] in self?.model.faceHost.visible == true ? self?.face.frame : nil }
        return face
    }

    func showFace() {
        face.show()
        talkHUD.update(model: model, faceVisible: true)
        invalidateAppControlSnapshots()
    }

    func showConversation(voice: Bool = false) {
        unhideForRequest()
        if !model.orbEnabled { showFace() } // the orb is already Babybear, so open its conversation
        if voice || model.orbEnabled { orbOverlay.showChat(voice: voice) }
        resumeOnboarding() // last, so that unfinished setup ends up key
        invalidateAppControlSnapshots()
    }

    func showCommands() {
        unhideForRequest()
        let hideFace: () -> Void = { [weak self] in self?.face.hide() }
        commands.show(commands: SoftmaxCommand.catalog(
            settings: { [weak self] in self?.showSettings(tab: $0) },
            summonCoglet: { [weak self] in self?.showConversation() },
            about: { [weak self] in self?.showAbout() },
            openConsole: { [weak self] in self?.showConsole() },
            hideFace: model.faceHost.visible ? hideFace : nil), model: model)
        invalidateAppControlSnapshots()
    }

    func showConsole() {
        unhideForRequest()
        if consoleController == nil {
            consoleController = ConsoleWindowController(model: model) { [weak self] in
                self?.updateActivationPolicy()
                self?.invalidateAppControlSnapshots()
            }
        }
        consoleController?.show()
    }

    func showAbout() {
        unhideForRequest()
        if aboutWindow == nil {
            aboutWindow = window(title: "About Softmax", size: NSSize(width: 420, height: 420), view: AboutView(model: model))
            aboutWindow?.identifier = NSUserInterfaceItemIdentifier("softmax.about")
        }
        aboutWindow?.makeKeyAndOrderFront(nil)
        updateActivationPolicy()
        invalidateAppControlSnapshots()
    }

    func quit() {
        if [.listening, .thinking, .speaking].contains(model.state) {
            unhideForRequest() // the question must be seen
            let alert = NSAlert()
            alert.messageText = "Quit and stop this conversation?"
            alert.informativeText = "Unsent audio will be discarded and speech will stop."
            alert.addButton(withTitle: "Quit Softmax"); alert.addButton(withTitle: "Cancel")
            guard alert.runModal() == .alertFirstButtonReturn else { return }
        }
        requestApplicationTermination()
    }

    /// AppKit's terminateLater enters a nested modal run loop. Enter from a
    /// native run-loop turn, not a Swift/main-dispatch job that would keep that
    /// executor occupied and starve the async cleanup and its deadline.
    private func requestApplicationTermination() {
        RunLoop.main.perform(inModes: [.default]) {
            MainActor.assumeIsolated { NSApp.terminate(nil) }
        }
    }

    private func updateActivationPolicy(activating: Bool = true) {
        guard !model.testing || activatesWindowsDuringTesting else { return }
        // A hidden app reports none of its windows visible. applicationDidUnhide settles the policy.
        policyAwaitsUnhide = NSApp.isHidden
        guard !policyAwaitsUnhide else { return }
        // A minimised window is still open: becoming an accessory would remove its Dock tile.
        let hasProductWindow = model.displaySurfaceHost.hasOpenWindows ||
            [settingsWindow, onboardingWindow, aboutWindow, consoleController?.window]
                .contains { $0?.isVisible == true || $0?.isMiniaturized == true }
        let policy: NSApplication.ActivationPolicy = hasProductWindow ? .regular : .accessory
        if NSApp.activationPolicy() != policy {
            NSApp.setActivationPolicy(policy)
        }
        if policy == .regular {
            installMainMenu()
            if activating { activateApp() }
        }
    }

    private func installMainMenu() {
        // SwiftUI's own menu also has a "Softmax" item, but no Edit menu.
        guard NSApp.mainMenu?.item(withTitle: "Edit") == nil else { return }
        let mainMenu = NSMenu()

        let appMenuItem = NSMenuItem(title: "Softmax", action: nil, keyEquivalent: "")
        let appMenu = NSMenu(title: "Softmax")
        let aboutItem = NSMenuItem(title: "About Softmax", action: #selector(openAboutMenuItem), keyEquivalent: "")
        aboutItem.target = self
        let settingsItem = NSMenuItem(title: "Settings…", action: #selector(openSettingsMenuItem), keyEquivalent: ",")
        settingsItem.target = self
        let quitItem = NSMenuItem(title: "Quit Softmax", action: #selector(quitMenuItem), keyEquivalent: "q")
        quitItem.target = self
        appMenu.addItem(aboutItem)
        appMenu.addItem(.separator())
        appMenu.addItem(settingsItem)
        appMenu.addItem(.separator())
        appMenu.addItem(NSMenuItem(title: "Hide Softmax", action: #selector(NSApplication.hide(_:)), keyEquivalent: "h"))
        let hideOthers = NSMenuItem(title: "Hide Others", action: #selector(NSApplication.hideOtherApplications(_:)), keyEquivalent: "h")
        hideOthers.keyEquivalentModifierMask = [.command, .option]
        appMenu.addItem(hideOthers)
        appMenu.addItem(NSMenuItem(title: "Show All", action: #selector(NSApplication.unhideAllApplications(_:)), keyEquivalent: ""))
        appMenu.addItem(.separator())
        appMenu.addItem(quitItem)
        appMenuItem.submenu = appMenu
        mainMenu.addItem(appMenuItem)

        let fileMenuItem = NSMenuItem(title: "File", action: nil, keyEquivalent: "")
        let fileMenu = NSMenu(title: "File")
        fileMenu.addItem(NSMenuItem(title: "Close Window", action: #selector(NSWindow.performClose(_:)), keyEquivalent: "w"))
        fileMenuItem.submenu = fileMenu
        mainMenu.addItem(fileMenuItem)

        mainMenu.addItem(EditMenu.item())

        // The Console's window takes Cmd+M and Cmd+H itself, ahead of this menu, so neither acts twice.
        let windowMenuItem = NSMenuItem(title: "Window", action: nil, keyEquivalent: "")
        let windowMenu = NSMenu(title: "Window")
        windowMenu.addItem(NSMenuItem(title: "Minimize", action: #selector(NSWindow.performMiniaturize(_:)), keyEquivalent: "m"))
        windowMenu.addItem(NSMenuItem(title: "Zoom", action: #selector(NSWindow.performZoom(_:)), keyEquivalent: ""))
        windowMenu.addItem(.separator())
        windowMenu.addItem(NSMenuItem(title: "Bring All to Front", action: #selector(NSApplication.arrangeInFront(_:)), keyEquivalent: ""))
        windowMenuItem.submenu = windowMenu
        mainMenu.addItem(windowMenuItem)

        NSApp.mainMenu = mainMenu
        NSApp.windowsMenu = windowMenu // AppKit lists the open windows here
    }

    @objc private func quitMenuItem() { quit() }
    @objc private func openAboutMenuItem() { showAbout() }
    @objc private func openSettingsMenuItem() { showSettings() }

    // Product native dispatch; the runtime actor owns transport, SDK admission
    // and durable sequencing. These closures neither grant authority nor run a guest.
    func installPendingDomainUpdatesSubscription(allowInTesting: Bool = false) {
        latestPendingDomainUpdates = model.faceHost.pendingDomainUpdates
        appContextSubscription = model.faceHost.$appContext.removeDuplicates().sink { [weak self] context in
            guard let self else { return }
            // @Published emits before the property changes, so keep the new value here.
            self.latestAppContext = context
            self.syncUpdateBubbles()
        }
        previousUnreadUpdatesTotal = latestPendingDomainUpdates.reduce(0) { $0 + $1.count }
        pendingUpdatesSubscription = model.faceHost.$pendingDomainUpdates.sink { [weak self] updates in
            guard let self else { return }
            let previous = self.previousUnreadUpdatesTotal
            let total = updates.reduce(0) { $0 + $1.count }
            self.previousUnreadUpdatesTotal = total
            self.latestPendingDomainUpdates = updates
            if total > previous, (allowInTesting || !self.model.testing),
               self.model.state != .onboarding, !self.model.faceHost.visible, !self.model.orbEnabled {
                self.showFace()
            }
            self.syncUpdateBubbles()
        }
    }

    func syncUpdateBubbles() {
        updateBubbles.sync(apps: latestAppContext, updates: latestPendingDomainUpdates, anchor: headFrame)
        orbOverlay.positionChat()
        syncReplyBubble()
    }

    private var headFrame: CGRect? {
        model.faceHost.visible ? face.frame : (model.orbEnabled ? orbOverlay.orbFrame : nil)
    }

    /// The reply sits above the head, the app icons and an open conversation.
    private func syncReplyBubble() {
        let stacked = [updateBubbles.visibleFrame, orbOverlay.chatFrame].compactMap { $0 }
        replyBubble.sync(anchor: headFrame.map { stacked.reduce($0) { $0.union($1) } })
    }

    private func replyChanged() {
        let showing = model.replies.presenter.visibleText != nil
        if showing, !replyShowing, !model.testing, model.state != .onboarding,
           !model.faceHost.visible, !model.orbEnabled {
            showFace()
        }
        replyShowing = showing
        syncReplyBubble()
    }

    private func installAppSurface() {
        orbOverlay.overheadObstructionFrame = { [weak self] in self?.updateBubbles.visibleFrame }
        orbOverlay.onGeometryChange = { [weak self] in self?.syncUpdateBubbles() }
        updateBubbles.onLayoutChange = { [weak self] in
            self?.orbOverlay.positionChat()
            self?.syncReplyBubble()
        }
        orbOverlay.onChatFrameChange = { [weak self] in self?.syncReplyBubble() }
        orbOverlay.onChange = { [weak self] in
            self?.syncReplyBubble()
            self?.invalidateAppControlSnapshots()
        }
        commands.onChange = { [weak self] in self?.invalidateAppControlSnapshots() }
        talkHUD.onChange = { [weak self] in self?.invalidateAppControlSnapshots() }
        face.onChange = { [weak self] in
            self?.syncUpdateBubbles()
            self?.invalidateAppControlSnapshots()
        }
        model.appSurfaceRoute = { [weak self] in self?.appRoute($0) }
        model.appFocusObservationEligible = { [weak self] window in
            guard let self else { return true }
            let owner: NSWindow?
            switch window {
            case "hub_pairing": owner = self.model.hubPairingNativeWindow
            case "sign_out_confirmation": owner = self.model.signOutNativeWindow
            case "keyboard_shortcuts": owner = self.model.keyboardShortcutsNativeWindow
            default: owner = self.appWindow(window)
            }
            return NativeFocusObservation.isEligible(owner: owner)
        }
        model.appInteractionAllowed = { [weak self] window in
            guard let self, !self.hasUnqualifiedAppModal else { return false }
            if self.model.keyboardShortcutsOpen { return window == "keyboard_shortcuts" }
            if self.model.signOutConfirmationOpen { return window == "sign_out_confirmation" }
            return self.model.hubPairingRoute == nil || window == "hub_pairing"
        }
        model.synchronizeAppSurface = { [weak self] in
            guard let self else { return }
            do {
                try self.synchronizeNativeWindowControls()
                try self.model.appControls.synchronizeNativeState(windows: Self.appWindows)
            }
            catch { self.model.appControlFailure(.invalidRegistration) }
        }
        model.appSurface = AppSurfaceAdapter(registry: model.appControls,
            captureState: { [weak self] in
                guard let self else { throw AppSurfaceFailure.unavailable }
                return try self.appSnapshot()
            }, currentRoute: { [weak self] in self?.appRoute($0) },
            canonicalRoute: Self.canonicalAppRoute, navigate: { [weak self] window, route in
                guard let self else { throw AppSurfaceFailure.unavailable }
                guard !self.hasUnqualifiedAppModal, self.model.hubPairingRoute == nil,
                      !self.model.signOutConfirmationOpen, !self.model.keyboardShortcutsOpen else { throw AppSurfaceFailure.unavailable }
                switch window {
                case "settings":
                    guard let tab = SettingsTab(route: route) else { throw AppSurfaceFailure.unsupported }
                    self.showSettings(tab: tab)
                case "onboarding":
                    guard let index = ["welcome", "permissions", "hub"].firstIndex(of: route) else {
                        throw AppSurfaceFailure.unsupported
                    }
                    self.model.onboardingStep = index
                case "chat":
                    // Keep an `.orb` anchor: only summon the face when the orb is not the anchor.
                    if !self.model.orbEnabled { self.showFace() }
                    self.orbOverlay.showChat(voice: route == "voice", typing: route == "chat")
                default:
                    guard self.appRoute(window) == route else { throw AppSurfaceFailure.unsupported }
                }
            }, open: { [weak self] window in
                guard let self else { throw AppSurfaceFailure.unavailable }
                guard !self.hasUnqualifiedAppModal, self.model.hubPairingRoute == nil,
                      !self.model.signOutConfirmationOpen, !self.model.keyboardShortcutsOpen else { throw AppSurfaceFailure.unavailable }
                switch window {
                case "settings": self.showSettings()
                case "about": self.showAbout()
                case "face": self.showFace()
                case "chat": self.showConversation(); self.orbOverlay.showChat(voice: false)
                case "command_palette": self.showCommands()
                case "orb": self.model.orbEnabled = true
                // There is no main window, and native onboarding/confirmations
                // cannot be fabricated or skip their own entry preconditions.
                default: throw AppSurfaceFailure.unsupported
                }
            }, close: { [weak self] window in
                guard let self else { throw AppSurfaceFailure.unavailable }
                guard !self.hasUnqualifiedAppModal, self.model.hubPairingRoute == nil,
                      !self.model.signOutConfirmationOpen, !self.model.keyboardShortcutsOpen else { throw AppSurfaceFailure.unavailable }
                switch window {
                case "face": self.face.hide()
                case "orb": self.model.orbEnabled = false
                case "command_palette": self.commands.close()
                case "settings", "about", "chat", "onboarding":
                    guard let native = self.appWindow(window) else { throw AppSurfaceFailure.unavailable }
                    native.performClose(nil)
                // Permission/identity confirmation and quit are not ordinary
                // close aliases. No keyboard injection or other-app control.
                default: throw AppSurfaceFailure.unsupported
                }
            })
        #if SOFTMAX_TEST_HOST
        // This isolated seam is the only event/mailbox owner for this launch.
        // It never configures or opens the production runtime's directory.
        if model.testing && ProcessInfo.processInfo.arguments.contains("--sdk-wire-proof-directory") { return }
        #endif
        if let adapter = model.appSurface {
            model.runtime.installAppSurface(adapter, refresh: { [weak self] in
                guard let self else { throw AppSurfaceFailure.unavailable }
                try self.refreshAppSurface()
            }, events: { [weak self] handler in
                self?.model.appControls.onChange = handler
            })
        }
        model.runtime.installMacOSSurface(MacOSAutomationSurface())
        model.runtime.installScreenSurface(ScreenSurfaceOwner(adapter: model.screenAdapter))
        model.observeScreenCapture()
        model.runtime.installOverlaySurface(OverlaySurfaceOwner { [weak self] in
            guard let self else { return OverlayAdapter() }
            return self.model.overlayAdapter
        })
    }

    /// S4a: hand each boot a fresh mailbox before the runtime starts. The owner
    /// drains `nextRunnable` into the adapter and honours stop/end-task fences.
    /// Skipped for the isolated SDK wire-proof process, which must not own this runtime.
    private func installBrowserSurface() {
        #if SOFTMAX_TEST_HOST
        if model.testing && ProcessInfo.processInfo.arguments.contains("--sdk-wire-proof-directory") { return }
        #endif
        model.runtime.installBrowserSurface { [weak self] mailbox in
            guard let self else { return }
            self.browserSurfaceOwner.attach(mailbox: mailbox, adapter: self.model.browserService.adapter)
        }
    }

    #if SOFTMAX_TEST_HOST
    private func startWireProof() {
        let args = ProcessInfo.processInfo.arguments
        guard model.testing, let i = args.firstIndex(of: "--sdk-wire-proof-directory"),
              args.indices.contains(i + 1) else { return }
        do {
            let profileIndex = args.firstIndex(of: "--sdk-wire-proof-profile")
            if let profileIndex, !args.indices.contains(profileIndex + 1) { throw AppSurfaceFailure.invalidArguments }
            let profile = profileIndex.map { args[$0 + 1] } ?? "views_focus"
            let proof = try AppSurfaceWireProof(model: model,
                directory: URL(fileURLWithPath: args[i + 1]).standardizedFileURL,
                credentialFixture: args.contains(WireProofCredentialFixture.flag),
                profile: profile, sensitiveResource: args.contains("--sdk-wire-proof-sensitive-resource"),
                refresh: { [weak self] in
                    guard let self else { throw AppSurfaceFailure.unavailable }
                    try self.refreshAppSurface()
                }, diagnosticContext: { [weak self] in
                    // Closed Boolean context only; never expose route strings,
                    // sheet/control text, window identity or registration values.
                    let sheets = NSApp.windows.compactMap { $0.attachedSheet }.filter { $0.isVisible }
                    return WireProofNativeContext(
                        hasUnqualifiedAppModal: self?.hasUnqualifiedAppModal ?? true,
                        modalWindowPresent: NSApp.modalWindow != nil,
                        visibleAttachedSheet: !sheets.isEmpty,
                        pairingOwnerMatches: sheets.contains { $0 === self?.model.hubPairingNativeWindow },
                        pairingRoutePresent: self?.model.hubPairingRoute != nil,
                        pairingOwnerVisible: self?.model.hubPairingNativeWindow?.isVisible == true,
                        registrationFailed: self?.model.appControlRegistrationFailed == true)
                })
            wireProof = proof; proof.start()
        } catch { model.appControlFailure(.unavailable) }
    }

    /// Test-only membership evidence, never an adapter or guest observation.
    /// Requires BOTH the isolated UI-test mode and an existing private temp dir.
    /// Each request is a fresh UUID; no control values/labels are serialized.
    /// Closed presentation-only driver, inside the validated catalog probe.
    /// Never updates the PTT machine, starts audio/runtime, or fabricates a panel.
    private func applyCatalogPresentation(_ command: String) throws {
        guard model.testing, model.runtime.state == .stopped,
              model.hubConnection == nil, model.onTalkChange != nil,
              !ProcessInfo.processInfo.arguments.contains("--sdk-wire-proof-directory") else {
            throw AppSurfaceFailure.unavailable
        }
        switch command {
        case "listening": model.talkState = .listening
        case "thinking": model.talkState = .thinking
        case "speaking": model.talkState = .speaking
        case "offline": model.talkState = .offline
        case "error": model.talkState = .error
        case "idle": model.talkState = .idle
        default: throw AppSurfaceFailure.invalidArguments
        }
        model.elapsed = 12
        model.level = 0.5
        model.onTalkChange?()
    }

    private func startCatalogProbe() {
        let arguments = ProcessInfo.processInfo.arguments
        guard model.testing, let index = arguments.firstIndex(of: "--catalog-probe-directory"),
              arguments.indices.contains(index + 1) else { return }
        let directory = URL(fileURLWithPath: arguments[index + 1]).standardizedFileURL
        let temporary = FileManager.default.temporaryDirectory.resolvingSymlinksInPath().path + "/"
        guard directory.resolvingSymlinksInPath().path.hasPrefix(temporary),
              let attributes = try? FileManager.default.attributesOfItem(atPath: directory.path),
              attributes[.type] as? FileAttributeType == .typeDirectory,
              (attributes[.posixPermissions] as? NSNumber)?.intValue == 0o700,
              (attributes[.ownerAccountID] as? NSNumber)?.uint32Value == getuid() else { return }
        // A closed prerequisite selector, not a sheet opener or credential
        // fixture. Only this validated, isolated DEBUG catalog launch owns it.
        if arguments.contains(CatalogSignOutFixture.flag) {
            do { catalogSignOutFixture = try CatalogSignOutFixture.install(into: model) }
            catch { model.appControlFailure(.unavailable); return }
        }
        CogletMenuButton.enableDiagnostics(true)
        struct Probe: Encodable {
            let request: String
            let revision: UInt64
            let registrationFailed: Bool
            let registrations: [ControlRegistry.Registration]
            let menuDiagnostics: CogletMenuButton.DiagnosticSnapshot
            let statusMenuHighlight: String?
            let signOutFixture: CatalogSignOutFixture.Witness?
            struct OrbOwner: Encodable {
                let windowVisible: Bool
                let rootIsButton: Bool
                let rootID: String?
                let rootRole: String?
                let rootEnabled: Bool
                let rootHidden: Bool
                let customActions: [String]
            }
            let nativeOrbOwners: [OrbOwner]
            let presentationFixtureEnabled: Bool
            let faceState: String
            let faceLevel: Double
            let faceStatus: String?
            let snapshot: Data?
            let unqualifiedModal: Bool
        }
        let timer = Timer(timeInterval: 0.1, repeats: true) { [weak self] timer in
            let shouldStop = MainActor.assumeIsolated { () -> Bool in
                guard let self else { return true }
                let input = directory.appendingPathComponent("request")
                guard let metadata = try? FileManager.default.attributesOfItem(atPath: input.path),
                      metadata[.type] as? FileAttributeType == .typeRegular,
                      (metadata[.size] as? NSNumber)?.intValue == 36,
                      let bytes = try? Data(contentsOf: input), bytes.count == 36,
                      let request = String(data: bytes, encoding: .utf8), UUID(uuidString: request) != nil,
                      request != self.lastCatalogProbeRequest else { return false }
                let presentationEnabled = arguments.contains("--catalog-presentation-fixture")
                let commandFile = directory.appendingPathComponent(request + ".presentation")
                if presentationEnabled, FileManager.default.fileExists(atPath: commandFile.path) {
                    guard let info = try? FileManager.default.attributesOfItem(atPath: commandFile.path),
                          info[.type] as? FileAttributeType == .typeRegular,
                          ((info[.size] as? NSNumber)?.intValue ?? 65) <= 16,
                          let bytes = try? Data(contentsOf: commandFile), bytes.count <= 16,
                          let command = String(data: bytes, encoding: .utf8) else { return true }
                    do { try self.applyCatalogPresentation(command) }
                    catch { return true } // Never acknowledge a failed presentation request.
                }
                // Refresh the real native owner before copying actual membership.
                self.model.synchronizeAppSurface?()
                let probe = Probe(request: request, revision: self.model.appControls.revision,
                    registrationFailed: self.model.appControlRegistrationFailed,
                    registrations: self.model.appControls.registrationInventory(),
                    menuDiagnostics: CogletMenuButton.diagnosticSnapshot,
                    statusMenuHighlight: self.statusMenu?.highlightedID,
                    signOutFixture: self.catalogSignOutFixture?.witness,
                    // Independent AppKit owner/action inventory: never derive
                    // custom action names or owning nodes from the registry.
                    nativeOrbOwners: NSApp.windows.filter {
                        $0.identifier?.rawValue == "softmax.orb"
                    }.map { panel in
                        let root = panel.contentView
                        return Probe.OrbOwner(windowVisible: panel.isVisible && !panel.isMiniaturized,
                            rootIsButton: root is NSButton,
                            rootID: root?.accessibilityIdentifier(),
                            rootRole: root?.accessibilityRole()?.rawValue,
                            rootEnabled: (root as? NSButton)?.isEnabled == true,
                            rootHidden: root?.isHiddenOrHasHiddenAncestor ?? true,
                            customActions: root?.accessibilityCustomActions()?.map { $0.name } ?? [])
                    },
                    presentationFixtureEnabled: presentationEnabled,
                    faceState: self.model.faceHost.driver.state.label,
                    faceLevel: BabybearPresentation(driver: self.model.faceHost.driver, routerInjured: self.model.faceHost.routerInjured).level,
                    faceStatus: self.model.faceHost.voiceStatus,
                    snapshot: try? Data(CogletTypes.CBORCodec.encodeProfile(self.appSnapshot())),
                    unqualifiedModal: self.hasUnqualifiedAppModal)
                do {
                    let output = try JSONEncoder().encode(probe)
                    try output.write(to: directory.appendingPathComponent("response.json"), options: .atomic)
                    self.lastCatalogProbeRequest = request
                } catch { return true } // UI test times out, never consumes a stale nonce.
                return false
            }
            if shouldStop { timer.invalidate() }
        }
        catalogProbeTimer = timer
        RunLoop.main.add(timer, forMode: .common)
        RunLoop.main.add(timer, forMode: .eventTracking)
    }
    #endif

    private static let appWindows = ["main", "menu_bar", "settings", "onboarding", "face", "chat", "orb", "hud",
        "command_palette", "about", "keyboard_shortcuts", "hub_pairing", "sign_out_confirmation", "quit_confirmation"]
    private func appWindow(_ id: String) -> NSWindow? {
        NSApp.windows.first { $0.identifier?.rawValue == "softmax." + id }
    }
    private var hasUnqualifiedAppModal: Bool {
        // Until every native confirmation/sheet has its own qualified owner,
        // refuse an incomplete snapshot rather than claim those panels closed.
        if NSApp.modalWindow != nil { return true }
        return NSApp.windows.contains {
            guard let sheet = $0.attachedSheet, sheet.isVisible else { return false }
            // The app-owned shortcuts sheet stays attached while AppKit animates
            // its dismissal after Done clears `keyboardShortcutsOpen`. It is still
            // our tracked window (appRoute reports it closed via the open flag),
            // so it must not fail-close the adapter mid-dismissal.
            if sheet === model.keyboardShortcutsNativeWindow
                || (!model.keyboardShortcutsOpen && sheet === model.keyboardShortcutsDismissingWindow) { return false }
            if model.hubPairingRoute != nil, sheet === model.hubPairingNativeWindow { return false }
            if model.signOutConfirmationOpen, sheet === model.signOutNativeWindow { return false }
            return true
        }
    }
    static func canonicalAppRoute(_ window: String, _ route: String) -> String {
        if window == "settings" { return SettingsTab(route: route)?.route ?? route }
        return route
    }

    private func appRoute(_ window: String) -> String? {
        if window == "menu_bar" { return model.menuBarOpen ? "menu" : nil }
        if window == "keyboard_shortcuts" {
            return model.keyboardShortcutsOpen && model.keyboardShortcutsNativeWindow?.isVisible == true ? "shortcuts" : nil
        }
        if window == "hub_pairing" {
            return model.hubPairingNativeWindow?.isVisible == true ? model.hubPairingRoute : nil
        }
        if window == "sign_out_confirmation" {
            return model.signOutConfirmationOpen && model.signOutNativeWindow?.isVisible == true ? "sign_out" : nil
        }
        guard let native = appWindow(window), native.isVisible, !native.isMiniaturized else { return nil }
        switch window {
        case "settings": return model.selectedTab.route
        case "onboarding":
            guard (0...2).contains(model.onboardingStep) else { return nil }
            return ["welcome", "permissions", "hub"][model.onboardingStep]
        case "chat": return orbOverlay.bubble.presentation == .halo ? "voice" : "chat"
        case "command_palette": return "commands"
        case "keyboard_shortcuts": return "shortcuts"
        case "face", "orb", "hud", "about", "main": return window
        // A dialog must supply its actual route before it is observable.
        default: return nil
        }
    }
    private func appSnapshot() throws -> CogletTypes.CBORValue {
        typealias Value = CogletTypes.CBORValue
        func object(_ fields: [(String, Value)]) -> Value {
            .map(fields.map { CogletTypes.CBORMapEntry($0.0, $0.1) })
        }
        func meter(_ elapsed: Double, _ level: Float) throws -> (Value, Value) {
            guard elapsed.isFinite, (0...120).contains(elapsed), level.isFinite, (0...1).contains(level) else {
                throw AppSurfaceFailure.unavailable
            }
            return (.unsigned(UInt64((elapsed * 1000).rounded(.down))), .unsigned(UInt64((Double(level) * 1000).rounded(.down))))
        }
        guard !model.appControlRegistrationFailed, !hasUnqualifiedAppModal else { throw AppSurfaceFailure.unavailable }
        let defaults = UserDefaults.standard
        let appearance = defaults.string(forKey: "appearance") ?? "System"
        let scale = defaults.object(forKey: "textScale") == nil ? 1.0 : defaults.double(forKey: "textScale")
        let textSize: String
        switch scale { case 1.0: textSize = "standard"; case 1.3: textSize = "large"; case 1.6: textSize = "largest"
        default: throw AppSurfaceFailure.unavailable }
        let modifierBits: [(UInt64, String)] = [(UInt64(NSEvent.ModifierFlags.command.rawValue), "command"),
            (UInt64(NSEvent.ModifierFlags.control.rawValue), "control"), (UInt64(NSEvent.ModifierFlags.option.rawValue), "option"),
            (UInt64(NSEvent.ModifierFlags.shift.rawValue), "shift")]
        let mask = modifierBits.reduce(UInt64(0)) { $0 | $1.0 }
        guard (0...127).contains(model.keySource.keyCode), model.keySource.modifiers & ~mask == 0 else {
            throw AppSurfaceFailure.unavailable
        }
        let modifiers = modifierBits.filter { model.keySource.modifiers & $0.0 != 0 }.map { Value.text($0.1) }
        let settings = object([("appearance", .text(appearance)), ("text_size", .text(textSize)),
            ("floating_orb", .boolean(model.orbEnabled)), ("talk_mode", .text(model.toggleMode ? "toggle" : "hold")),
            ("sound_cues", .boolean(model.startSound)), ("launch_at_login", .text(model.loginItem.rawValue)),
            ("hotkey", object([("key_code", .unsigned(UInt64(model.keySource.keyCode))), ("modifiers", .array(modifiers))]))])
        let pttMeter = try meter(model.elapsed, model.level)
        let hudMeter = try meter(talkHUD.surfaceElapsed, talkHUD.surfaceLevel)
        let ptt = object([("state", .text(model.talkState.rawValue)), ("visible", .boolean(model.faceHost.visible || talkHUD.surfaceVisible)),
            ("elapsed_ms", pttMeter.0), ("level", pttMeter.1)])
        let hud = object([("state", .text(talkHUD.surfaceState)), ("visible", .boolean(talkHUD.surfaceVisible)),
            ("elapsed_ms", hudMeter.0), ("level", hudMeter.1)])
        let faceState = object([("visible", .boolean(appRoute("face") != nil)),
            ("mode", .text(model.faceHost.compact ? "compact" : "full")),
            ("expression", .text(model.faceHost.driver.expression.rawValue)),
            ("status", .text(model.faceHost.driver.state.label.lowercased()))])
        let hub: String
        switch model.hubConnection?.state ?? .offline { case .connected: hub = "connected"
        case .connecting: hub = "connecting"; case .offline: hub = "offline" }
        let windows = Self.appWindows.map { id -> Value in
            let route = appRoute(id)
            return object([("window", .text(id)), ("open", .boolean(route != nil)), ("route", route.map(Value.text) ?? .null)])
        }
        let snapshot = object([("revision", .unsigned(model.appControls.revision)), ("windows", .array(windows)),
            ("focus", try model.appControls.focusedControl()), ("settings", settings), ("ptt", ptt), ("hud", hud),
            ("hub", .text(hub)), ("face", faceState)])
        try AppCBORCodec.validate("app-state-result", snapshot)
        return snapshot
    }

    private func window<V: View>(title: String, size: NSSize, view: V) -> NSWindow {
        let window = NSWindow(contentRect: NSRect(origin: .zero, size: size),
                              styleMask: [.titled, .closable, .miniaturizable, .resizable], backing: .buffered, defer: false)
        window.title = title
        window.isReleasedWhenClosed = false
        window.contentMinSize = size
        window.delegate = self
        // The native host already labels this window. A second, synthetic SwiftUI
        // AX container can retain stale hit geometry after scrolling its children.
        // Keep semantic groups on the content, not around the whole window.
        let host = SoftmaxHostingView(rootView: SoftmaxWindowRoot { view })
        host.setAccessibilityLabel(title)
        window.contentView = host
        window.center()
        SoftmaxWindowExclusionRegistry.shared.register(window)
        return window
    }
}