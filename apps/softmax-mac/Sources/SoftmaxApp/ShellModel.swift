import CogletTypes
import ApplicationServices
import SwiftUI
import AppKit
import AVFoundation
import CoreGraphics
import ServiceManagement
import SoftmaxCore
import FaceMac
import Combine
import SoftmaxRuntime
import SoftmaxAppSurface

@MainActor
final class ShellModel: ObservableObject {
    lazy var appControls = ControlRegistry(revision: 0, interactionAllowed: { [weak self] window in
        self?.appInteractionAllowed?(window) ?? false
    }, focusObservationEligible: { [weak self] window in
        self?.appFocusObservationEligible?(window) ?? true
    }) { [weak self] window in
        self?.appSurfaceRoute?(window)
    }
    // Installed by the actual window owner; absent ownership is unavailable.
    var appSurfaceRoute: ((String) -> String?)?
    var appInteractionAllowed: ((String) -> Bool)?
    // Unknown focus ownership remains eligible: only positive supersession excludes it.
    var appFocusObservationEligible: ((String) -> Bool)?
    var appSurface: AppSurfaceAdapter?
    #if SOFTMAX_TEST_HOST
    var wireProofShortcutPresses = 0
    // Isolated DEBUG proof only: reads the actual SwiftUI State binding, never
    // used in adapter snapshots/events or installed in a production launch.
    var wireProofSecureCode: (() -> String)?
    #endif
    var synchronizeAppSurface: (() -> Void)?
    var hubPairingRoute: String? {
        didSet { if hubPairingRoute != oldValue { synchronizeAppSurface?() } }
    }
    var signOutConfirmationOpen = false {
        didSet { if signOutConfirmationOpen != oldValue { synchronizeAppSurface?() } }
    }
    @Published var keyboardShortcutsOpen = false {
        didSet {
            guard keyboardShortcutsOpen != oldValue else { return }
            // Remember the sheet being dismissed: it stays attached during
            // AppKit's dismiss animation even if SwiftUI already cleared the owner.
            keyboardShortcutsDismissingWindow = keyboardShortcutsOpen ? nil : keyboardShortcutsNativeWindow
            synchronizeAppSurface?()
        }
    }
    weak var keyboardShortcutsNativeWindow: NSWindow?
    weak var keyboardShortcutsDismissingWindow: NSWindow?
    weak var hubPairingNativeWindow: NSWindow?
    weak var signOutNativeWindow: NSWindow?
    @Published var onboardingStep = 0 {
        didSet {
            guard onboardingStep != oldValue else { return }
            do { try appControls.nativeStateChanged() }
            catch { appControlFailure(.exhausted) }
            synchronizeAppSurface?()
        }
    }
    var menuBarOpen = false {
        didSet {
            if menuBarOpen != oldValue { synchronizeAppSurface?() }
            if menuBarOpen { realtimeVoice?.activity() }
        }
    }
    // Read by the adapter and proof probes. A mount can fail during a SwiftUI
    // update, so latching failure must not invalidate the view being mounted.
    private(set) var appControlRegistrationFailed = false
    func appControlFailure(_ failure: ControlRegistryFailure) {
        // Never log native values, errors, tokens or text-field input.
        appControlRegistrationFailed = true
    }
    lazy var mcpSettings = MCPSettingsOwner(runtime: runtime)
    let updates = UpdateController()
    let runtime: RuntimeHost
    private static func makeRuntime() -> RuntimeHost {
        let args = ProcessInfo.processInfo.arguments
        #if SOFTMAX_TEST_HOST
        if args.contains("--ui-testing"), let i = args.firstIndex(of: "--runtime-lifecycle-proof-directory"), args.indices.contains(i + 1) {
            return RuntimeHost(directory: URL(fileURLWithPath: args[i + 1]))
        }
        #endif
        return RuntimeHost()
    }
    /// Set before `faceHost` is first used.
    lazy var softmaxSignIn: SoftmaxSignInSession = {
        let session = SoftmaxSignInSession.makeProduction(testing: testing)
        session.onChange = { [weak self] in
            self?.bearAppearanceReader.wakeNow()
        }
        return session
    }()
    lazy var bears = BearLooks()
    lazy var bearAppearanceReader = BearAppearanceReader(looks: bears, signInSession: softmaxSignIn)
    lazy var faceHost = FaceHost(shell: self)
    lazy var replies: ReplyController = makeReplyController()
    lazy var browserTurnTools: BrowserTurnTools = BrowserTurnTools(
        adapter: { [unowned self] in browserService.adapter },
        currentTurn: { [unowned self] in faceHost.hubConversation.turn },
        wholeTasks: { [unowned self] in browserService.wholeTasks },
        launchBrowser: { [unowned self] in
            // A running browser may be missing its extension: do not open another one.
            guard let entry = browserService.launchCandidate(isRunning: {
                !NSRunningApplication.runningApplications(withBundleIdentifier: $0.bundleID).isEmpty
            }), let url = NSWorkspace.shared.urlForApplication(withBundleIdentifier: entry.bundleID) else { return false }
            let configuration = NSWorkspace.OpenConfiguration()
            NSWorkspace.shared.openApplication(at: url, configuration: configuration) { _, _ in }
            return true
        },
        checksEdits: { [unowned self] in browserService.checksEdits },
        blocked: { [unowned self] notice, turn in
            guard !testing else { return }
            if notice.id == BlockedNotice.extensionOff.id {
                extensionRecovery.show(adapter: browserService.adapter, turn: turn,
                                       request: browserTurnTools.recoveryRequest(for: turn)) { [weak self] request in
                    self?.continueAfterExtensionEnable(request)
                }
            } else { blockedNotices.show(notice, turn: turn) }
        }
    )
    let blockedNotices = BlockedNoticePresenter()
    lazy var extensionRecovery = BrowserExtensionRecovery(notices: blockedNotices)
    lazy var permissionRecovery = PermissionRequestRecovery(notices: blockedNotices)
    /// Speech hints for `recognizer` alone: no online route may get them.
    var projectNames = ProjectNames()
    lazy var recognizer: LocalSpeechInput = LocalSpeechInput { [weak self] in self?.projectNames.all ?? [] }
    var realtimeVoice: AppRealtimeVoice?
    func stopHandsFree() {
        handsFree = false
        realtimeVoice?.stopHandsFree()
    }
    let foregroundObserver = ForegroundAppObserver()
    let screenContext = ScreenContextObserver()
    lazy var cogentConnection: CogentConnection = makeCogentConnection()
    private var cogentSubscription: AnyCancellable?
    private func makeCogentConnection() -> CogentConnection {
        let connection = CogentConnection(reader: ConsoleCohortReader(signInSession: softmaxSignIn),
                                          session: softmaxSignIn)
        cogentSubscription = connection.$state.removeDuplicates().dropFirst().sink { [weak self] _ in self?.objectWillChange.send() }
        return connection
    }
    var localHubSupervisor: CogentHubSupervisor?
    var computerBridge: ComputerDomainBridge? {
        didSet {
            computerBridge?.onRegistrationChanged = { [weak self] registered in
                self?.setComputerBridgeRegistered(registered)
            }
            setComputerBridgeRegistered(false)
        }
    }
    var runtimeRouteTask: Task<Void, Never>?
    var reconciledDestination: HubDestination?
    lazy var computerScreenOwner = ScreenSurfaceOwner(adapter: screenAdapter)
    let computerOverlayOwnerID = "computer-domain"

    var pttFocusSeq: UInt64?
    var hubWasConnected = false
    var authoritativePendingDomainUpdates: [HubPendingDomainUpdate] = []
    var inFlightDomainConsumes: [String: String] = [:]
    /// Closed here, but possibly still listed by the router.
    var dismissedUpdateIDs: Set<String> = []
    var realtimeEventDelivery: Task<Void, Never>?
    @Published var activeVoiceRoute: VoiceRoute = .localMac // no UserDefaults access at property-init time
    @Published var voiceRouteReason: String?
    @Published var preferredVoiceRoute: VoiceRoute = .localMac {
        didSet {
            guard !testing else { return }
            UserDefaults.standard.set(preferredVoiceRoute.rawValue, forKey: "voiceRoute")
            realtimeVoice?.routeChanged()
        }
    }
    var voiceRouteLabel: String {
        switch activeVoiceRoute {
        case .openaiRealtime: "OpenAI Realtime"
        case .geminiLive: "Gemini Live"
        case .localMac: "On-device Mac speech"
        case .text: "Text only"
        }
    }
    /// Why another voice is in use, or what the last turn ran into. Settings and the Console say the same.
    var voiceRouteNotice: String? {
        voiceRouteReason.map { reason in
            let why = VoiceNotices.fallback(reason)
            return activeVoiceRoute == preferredVoiceRoute
                ? "The last voice turn had a problem: \(why)."
                : "\(voiceRouteLabel) is in use for now, because \(why)."
        }
    }
    @Published private(set) var hubConnection: HubConnection?
    private(set) var hubReconnectTriggers: HubReconnectTriggers?
    var hubStatus: String {
        switch hubConnection?.state ?? .offline {
        case .connected: return "Router connected"
        case .connecting: return "Router connecting…"
        case .offline: return "Router offline"
        }
    }
    /// Startup is independent of microphone permissions and voice lifecycle.
    /// Isolated UI/snapshot runs never instantiate a Keychain store or transport.
    func configureHub() {
        guard !testing, !headlessRoomHost, !runtime.isTerminating else { return }
        warmAppInventory()
        if hubConnection == nil {
            let helper = Bundle.main.bundleURL.appendingPathComponent("Contents/Helpers/softmax-hub-link")
            #if DEBUG
            let store: any HubStore = DevelopmentHubStore()
            #else
            let store: any HubStore = KeychainHubStore()
            #endif
            let connection = HubConnection(account: HubAccount(store: store),
                                           link: ProcessHubLink(executable: helper))
            connection.onConversation = { [weak self] event in
                guard let self else { return }
                if case .presenceUpdate(_, let activeApp, let badge, let pendingUpdates) = event {
                    self.applyHubPresenceUpdate(activeApp: activeApp, badge: badge, pendingUpdates: pendingUpdates)
                } else { self.receiveHubTurnEvent(event) }
            }
            connection.replyModeChanged(audio: replies.modes.speaks)
            connection.changed = { [weak self, weak connection] in self?.hubConnectionChanged(connection) }
            let environment = ProcessInfo.processInfo.environment
            var manageLocal = true
            #if DEBUG
            manageLocal = environment["SOFTMAX_DEVELOPMENT_HUB_DIRECTORY"] == nil
                || environment["SOFTMAX_LOCAL_COGENT_HUB_ROOT"] != nil
            #endif
            connection.expectsLocalManagedHub = manageLocal
            if manageLocal {
                let root = environment["SOFTMAX_LOCAL_COGENT_HUB_ROOT"].map { URL(fileURLWithPath: $0) }
                    ?? FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent("Library/Application Support/Softmax/hub")
                let supervisor = CogentHubSupervisor(
                    executable: Bundle.main.bundleURL.appendingPathComponent("Contents/Helpers/coglet-hub"),
                    root: root,
                    signInSession: softmaxSignIn
                )
                supervisor.paired = { [weak self, weak connection] pairing in
                    connection?.setLocalManagedPairing(pairing)
                    if pairing == nil { self?.computerBridge?.stop(); self?.setComputerBridgeRegistered(false) }
                    self?.reconcileHubRuntime(force: true)
                }
                supervisor.faceElsewhere = { [weak self] in self?.faceHost.setElsewhere($0) }
                supervisor.appearanceChanged = { [weak self] in self?.bearAppearanceReader.appearanceChanged() }
                supervisor.cogoraConnected = { [weak self] in self?.bearAppearanceReader.hubStreamConnected = $0 }
                localHubSupervisor = supervisor
                let toolSnapshot = agentToolSnapshot
                observeAgentToolPlugins()
                computerBridge = ComputerDomainBridge(pluginCatalog: { .init(value: toolSnapshot.load()) },
                                                      wholeBrowserTasks: { BrowserPolicyStore().wholeTasks },
                                                      currentTurn: { [weak self] in self?.faceHost.hubConversation.turn }) { [weak self] call in
                    guard let self else { return .init(value: ["error": "Unavailable"]) }
                    return .init(value: await self.performComputerCall(call.value))
                }
            }
            hubConnection = connection
            hubReconnectTriggers = HubReconnectTriggers(connection: connection)
            hubReconnectTriggers?.watchNetwork()
        }
        hubConnection?.start()
        startLocalHubIfReady()
        configureCogentConnection()
        foregroundObserver.changed = { [weak self] in
            self?.hubConnection?.foregroundChanged($0)
            self?.realtimeVoice?.activity()
        }
        foregroundObserver.contextChanged = { [weak self] in self?.faceHost.appContext.updateApps(from: $0) }
        foregroundObserver.start()
        reconcileScreenContext()
        if let snapshot = foregroundObserver.snapshot { hubConnection?.foregroundChanged(snapshot) }
    }
    func hubConnectionChanged(_ connection: HubConnection?) {
        configureCogentConnection()
        // The router retries by itself, so a failed Reconnect router is over once it connects.
        if connection?.state == .connected, message == Self.routerReconnectionFailure { message = nil }
        objectWillChange.send()
        faceHost.updateFromShell()
        reconcileHubRuntime(force: true)
        startLocalHubIfReady()
        if connection?.state != .connected {
            clearHubPresenceState()
            hubWasConnected = false
            cancelHubConversation(); realtimeVoice?.hubDisconnected()
            realtimeVoice?.syncConversationMode()
        } else {
            realtimeVoice?.syncConversationMode()
            if !hubWasConnected {
                // Transition only: cloud voice prewarm needs the hub's token broker.
                hubWasConnected = true
                realtimeVoice?.hubConnected()
            }
        }
    }
    #if SOFTMAX_TEST_HOST
    /// Isolated wire-proof seam only: the sole non-production writer of
    /// `hubConnection`. It never replaces an existing connection and requires
    /// the UI-testing launch with a stopped runtime (no production override).
    func installWireProofHubFixture(_ connection: HubConnection) throws {
        guard testing, runtime.state == .stopped, hubConnection == nil else { throw HubError.unavailable }
        connection.onConversation = { [weak self] event in
            guard let self else { return }
            if case .presenceUpdate(_, let activeApp, let badge, let pendingUpdates) = event {
                self.applyHubPresenceUpdate(activeApp: activeApp, badge: badge, pendingUpdates: pendingUpdates)
            } else { self.receiveHubTurnEvent(event) }
        }
        connection.changed = { [weak self, weak connection] in
            if connection?.state != .connected { self?.clearHubPresenceState() }
            self?.objectWillChange.send(); self?.faceHost.updateFromShell()
        }
        hubConnection = connection
        faceHost.updateFromShell()
    }
    #endif
    var runtimeSubscription: AnyCancellable?
    var speechDelivery: Task<Void, Never>?
    func openRuntimeLogs() { NSWorkspace.shared.open(runtime.directory.appendingPathComponent("logs")) }
    let testing: Bool
    let headlessRoomHost: Bool
    private(set) var adapterHostSupervisor: AdapterHostSupervisor?
    /// Single registry of built-in and external plugins (docs/design/softmax-mac-plugins.md).
    let plugins: PluginRegistry = {
        let registry = PluginRegistry()
        for descriptor in BuiltInPlugins.descriptors { registry.register(descriptor) }
        for capability in ComputerUseCapability.allCases { registry.register(capability.descriptor) }
        return registry
    }()
    /// Local intents matched before hub delivery (see `deliverConversation`).
    /// Test seam: set `appLauncher` before first use to replace the NSWorkspace-backed launcher.
    var appLauncher: AppLaunching?
    /// Test seam: set before first use of `voiceCommands` to replace the NSWorkspace-backed opener.
    var screenSharingOpener: ScreenSharingOpening?
    lazy var voiceCommands: VoiceCommandRouter = makeVoiceCommandRouter()
    /// Latest local confirmation for a handled voice command (never a hub turn).
    @Published var localReply: String?
    /// Set by `recordLocalTurn`; `submitText` skips its own user-text append when true.
    var localTurnRecorded = false
    var localBrowserScroll: LocalBrowserScroll?
    var unconfirmedPageAction: LocalPageAction?
    var localScrollContext: ((ConversationSource, UInt64) -> Bool)?
    /// Typed entry point for other plugins / voice commands: `shell.displaySurfaces.open(...)`.
    /// Enablement follows the `display-surfaces` plugin (default on); disabling closes every surface.
    let displaySurfaceHost = AppKitDisplaySurfaceHost()
    lazy var displaySurfaces: DisplaySurfaceManager = {
        let host = displaySurfaceHost
        let manager = DisplaySurfaceManager(host: host)
        host.policyProvider = { [unowned manager] in manager.policy }
        host.surfaceRegistry = manager.surfaceRegistry
        plugins.attachDisplaySurfaces(manager)
        host.liveRegistrationProvider = { [unowned manager] in manager.liveStreams[$0] }
        return manager
    }()
    private lazy var displaySurfacesPlugin: DisplaySurfacesPlugin = DisplaySurfacesPlugin(manager: displaySurfaces)
    lazy var screenAnnotations = ScreenAnnotationOverlay()
    /// Offers Dismiss Overlay in the status menu while marks are up.
    @Published var annotationsVisible = false
    /// Registers the built-in display-surfaces plugin; it activates only while enabled.
    func configureDisplaySurfaces() {
        plugins.register(displaySurfacesPlugin)
        screenAnnotations.onVisibilityChanged = { [weak self] in self?.annotationsVisible = $0 }
        displaySurfaces.onUIEvent = { [weak self] id, event in
            guard let self, self.computerBridgeRegistered else { return }
            self.computerBridge?.sendUIEvent(surface: id, event: event)
        }
        displaySurfaces.annotationHost = screenAnnotations
        displaySurfaces.setEnabled(plugins.isEnabled(DisplaySurfaceManager.pluginID))
    }
    private var pluginsSubscription: AnyCancellable?
    private var agentToolsSubscription: AnyCancellable?
    let music = AppleScriptMusicController()
    let appleScript = AppleScriptPlugin()
    lazy var spotify = SpotifyAccount(keychain: testing ? EmptyKeychain() : SecurityHubKeychain(), send: SpotifyWeb.send)
    lazy var spotifySignIn: SpotifySignInFlow = makeSpotifySignIn()
    /// A method, because Swift 6 refuses the awaiting closure in a property's initial value.
    private func makeSpotifySignIn() -> SpotifySignInFlow {
        SpotifySignInFlow(account: spotify, findID: { [weak self] in
            guard let self, !self.testing, let root = self.localHubSupervisor?.root else { return nil }
            return await HubAccounts.spotifyClientID(root: root)
        })
    }
    lazy var reminders = RemindersCore(isEnabled: { [unowned self] in self.plugins.isEnabled(RemindersCore.pluginID) })
    private var reminderClock: ReminderClock?
    private let calendar = CalendarCore(reader: EventKitCalendar())
    lazy var accounts: ConnectedAccounts = makeAccounts()
    private var accountsSubscription: AnyCancellable?
    private func makeAccounts() -> ConnectedAccounts {
        let accounts = ConnectedAccounts(ask: { [weak self] service, action, account in
            guard let self, !self.testing, let root = self.localHubSupervisor?.root else { return .failed }
            return await HubAccounts.ask(service, action, account: account, root: root)
        }, open: { NSWorkspace.shared.open($0) })
        accountsSubscription = accounts.objectWillChange.sink { [weak self] _ in self?.objectWillChange.send() }
        return accounts
    }
    /// Agent-facing plugin tools (display.*, apps.launch, screen_share.connect, music.*, system.volume, system.battery_disk, reminders.*, calendar.events, slack.search, github.notifications, gmail.search, clipboard.write, files.find, window.arrange, media.*), gated per plugin.
    lazy var agentTools: AgentToolDispatcher = AgentToolDispatcher(
        surfaces: displaySurfaces,
        launcher: { [unowned self] in self.appLauncher ?? self.defaultAppLauncher },
        opener: { [unowned self] in self.screenSharingOpener ?? self.defaultScreenSharingOpener },
        music: music,
        spotify: spotify,
        reminders: reminders,
        calendar: calendar,
        volume: SystemVolumeController(),
        batteryDisk: SystemBatteryDiskReader(),
        clipboard: PasteboardClipboard(),
        files: SpotlightFileSearch(),
        appleScript: appleScript,
        windows: AXWindowArranger(),
        media: GeminiMedia.live(testing: testing),
        web: WebSearchPlugin(),
        screen: computerScreen,
        quitter: WorkspaceAppQuitter(),
        plugins: plugins)
    /// `screen.capture` for the router. It has its own capture adapter: the session switch and the
    /// coglets of the local runtime share none of its consent, frames or rate limit.
    lazy var computerScreen: ComputerScreenCapture = {
        let screen = ComputerScreenCapture()
        plugins.register(screen)
        return screen
    }()
    /// Main-actor snapshot of the enabled plugin tools; read by the bridge's registration lane.
    let agentToolSnapshot = AgentToolSnapshot()
    lazy var defaultAppLauncher: AppLaunching = WorkspaceAppLauncher()
    lazy var defaultScreenSharingOpener: ScreenSharingOpening = WorkspaceScreenSharingOpener()
    /// Re-registers the Computer domain whenever a tool-bearing plugin is toggled.
    func observeAgentToolPlugins() {
        agentToolSnapshot.store(agentTools.catalog())
        var last = agentTools.catalog().compactMap { $0["name"] as? String }
        reminderClock = ReminderClock(core: reminders, presenter: replies.presenter) { [weak self] isNew in
            guard let self else { return false }
            return RemindersCore.mayShow(
                isNew: isNew, busy: self.state == .onboarding || self.turnIsActive || self.faceHost.speech.active,
                babybearVisible: self.faceHost.visible || self.orbEnabled)
        }
        agentToolsSubscription = plugins.objectWillChange
            .receive(on: DispatchQueue.main)
            .sink { [weak self] _ in
                guard let self else { return }
                let catalog = self.agentTools.catalog()
                self.agentToolSnapshot.store(catalog)
                let now = catalog.compactMap { $0["name"] as? String }
                guard now != last else { return }
                if now.contains(CalendarCore.eventsTool), !last.contains(CalendarCore.eventsTool), !self.testing {
                    self.calendar.switchedOn()
                }
                last = now
                self.reminders.enabledChanged()
                self.computerBridge?.refreshCatalog()
            }
    }

    func configureExternalAdapters() {
        guard !testing else { return }
        guard adapterHostSupervisor == nil else { return }
        let supervisor = AdapterHostSupervisor()
        supervisor.onChange = { [weak self, weak supervisor] in
            if let self, let supervisor { self.plugins.syncAdapters(supervisor) }
            self?.objectWillChange.send()
        }
        adapterHostSupervisor = supervisor
        supervisor.refresh()
    }
    @Published var machine: AppStateMachine {
        didSet {
            // Runtime owns external speech/hub transitions; keep barge-in in sync.
            if machine.state != oldValue.state { ptt.setState(machine.state) }
        }
    }
    @Published var permissions = PermissionSnapshot(microphone: .unknown, inputMonitoring: .unknown)
    @Published private(set) var settingsConsent = (accessibility: "unknown", screenRecording: "unknown")
    let guidedPermissions = GuidedPermissions()
    @Published var requestingSettingsPermissions = false
    @Published var loginItem: LoginItemStatus = .unknown
    /// Sticky shell failure from an explicit user command (login item, link, copy).
    @Published var message: String?
    /// Failure of the most recent voice turn; cleared when the next turn starts.
    @Published private(set) var voiceTurn = VoiceTurnAttention()
    var attentionMessage: String? { message ?? voiceTurn.failure }
    static let routerReconnectionFailure = "Could not complete router reconnection."
    func recordVoiceTurnDelivered() { voiceTurn.turnDelivered() }
    /// Said above Babybear too: a turn that fails in silence looks like one that was never heard.
    func recordVoiceTurnFailed(_ failure: String) { voiceTurn.turnFailed(failure); replies.presenter.notice(failure) }
    /// Asks the Plugins tab to open Google Accounts, once.
    @Published var googleAccountsRequested = false
    @Published var selectedTab: SettingsTab = .general {
        didSet {
            #if SOFTMAX_TEST_HOST
            SettingsArrowCapture.record(.selectionSet) { .init(selected: selectedTab, previous: oldValue) }
            #endif
            guard selectedTab != oldValue else { return }
            keySource.cancelRecording()
            do { try appControls.nativeStateChanged() }
            catch { appControlFailure(.exhausted) }
            synchronizeAppSurface?()
        }
    }
    @Published var talkState: AppState = .idle
    @Published var level: Float = 0
    @Published var elapsed: TimeInterval = 0
    @Published var recordingKey = false
    @Published var hotkeyName = "Right Option"
    @Published var toggleMode = UserDefaults.standard.bool(forKey: "talkToggle") {
        didSet { ptt.mode = toggleMode ? .toggle : .hold; UserDefaults.standard.set(toggleMode, forKey: "talkToggle") }
    }
    @Published var startSound = UserDefaults.standard.bool(forKey: "talkStartSound") {
        didSet { UserDefaults.standard.set(startSound, forKey: "talkStartSound") }
    }
    let keySource = GlobalTalkKey()
    private var hotkeyRecordingSubscription: AnyCancellable?
    let cues = SoundCues()
    private let drawingCues = SoundCues()
    /// Session-only opt-in: a relaunch always returns to privacy-first PTT.
    @Published var handsFree = false {
        didSet { if handsFree != oldValue { realtimeVoice?.captureModeChanged() } }
    }
    @Published var handsFreeLive = false
    let captureModePlayback = CaptureModePlayback()
    private lazy var microphoneCapture = EngineAudioCapture()
    lazy var ptt = PushToTalk(keys: keySource, audio: microphoneCapture)
    var updateAudioIsActive: Bool {
        handsFreeLive || (ptt.state == .listening && !microphoneCapture.captureFailed)
            || faceHost.observedPlayback.hasPendingAudio
            || cues.isPlaying || drawingCues.isPlaying
    }
    /// A restart now would lose a request. The router's turn outlives `sendingText` and voice.
    var turnIsActive: Bool {
        [.listening, .thinking, .speaking].contains(state) || sendingText || faceHost.hubConversation.turn != nil
    }
    /// A restart now would interrupt the person. `NSApp.isActive` is not enough: a menu bar app can
    /// stay active with no window after its last panel closes, which would hold an update for good.
    var isInUse: Bool {
        updateAudioIsActive || turnIsActive || menuBarOpen || NSApp.keyWindow?.isVisible == true
    }
    @Published var liveTranscript = LiveTranscript()
    var onTalkChange: (() -> Void)?
    /// A hub-initiated (proactive) Face turn began: surface Babybear even when closed.
    var onProactiveFaceActivity: (() -> Void)?
    /// Option/PTT key-down, before capture starts: show Babybear immediately.
    var onTalkWillStart: (() -> Void)?
    var routePermissions: (() -> Void)?
    var routeConnections: (() -> Void)?
    @Published var conversationTurns: [String] = []
    @Published private(set) var sendingText = false
    @Published private(set) var textSendError: String?
    var routerConnected: Bool { hubConnection?.state == .connected }
    /// True while the Computer-domain bridge holds a registered session with the local hub.
    @Published private(set) var computerBridgeRegistered = false
    func setComputerBridgeRegistered(_ connected: Bool) {
        guard computerBridgeRegistered != connected else { return }
        computerBridgeRegistered = connected
        faceHost.updateFromShell()
    }
    /// A router the user can actually converse through (companion domains are never gated on the bridge).
    var hasWorkingRouter: Bool { hasWorkingRouter(hasCompanionPresence: faceHost.presenceBadge != nil || !faceHost.pendingDomainUpdates.isEmpty) }
    // FacePanelHost calls this during lazy construction, before faceHost is assigned.
    func hasWorkingRouter(hasCompanionPresence: Bool) -> Bool {
        guard routerConnected else { return false }
        if hubConnection?.isLocalManaged == true, hubConnection?.conversationDestination == .remote, computerBridge != nil {
            return computerBridgeRegistered || hasCompanionPresence
        }
        return true
    }
    /// Babybear renders injured (head-wrap, dazed eyes, `.dead` ring) when there is no working router,
    /// or when a local-managed hub routes to the remote Computer domain that has not registered yet.
    var shouldShowRouterInjured: Bool { !hasWorkingRouter }
    var canSendText: Bool {
        guard hasWorkingRouter, !sendingText else { return false }
        if hubConnection?.conversationDestination == .remote {
            return hubConnection?.conversationSupported == true
        }
        return runtime.canSubmitTranscript
    }

    func submitText(_ draft: String, image: ConversationImage? = nil) async -> Bool {
        let words = draft.trimmingCharacters(in: .whitespacesAndNewlines)
        let text = words.isEmpty && image != nil ? "What is in this picture?" : words
        guard !text.isEmpty, text.utf8.count <= 4096, canSendText else { return false }
        sendingText = true; textSendError = nil
        localTurnRecorded = false
        defer { sendingText = false }
        do {
            if let image {
                guard let connection = hubConnection, connection.conversationDestination == .remote,
                      connection.conversationImagesSupported else {
                    textSendError = "Image not sent — this router does not support pasted images. Your draft is kept."
                    return false
                }
                // No local command shortcuts, runtime fallback or Cogent image upload.
                cancelHubConversation(); replies.presenter.clear()
                let id = UUID().uuidString.lowercased()
                faceHost.hubConversation.begin(id)
                do { try connection.conversationImageTurn(text: text, turnID: id, image: image) }
                catch { faceHost.hubConversation.stop(); throw error }
            } else {
                try await deliverConversation(text, source: .text, generation: runtime.generation, localScrollRequest: draft)
            }
        } catch {
            textSendError = hubConnection?.conversationDestination == .remote
                ? "Message not sent — check router connection and conversation support."
                : Self.runtimeSendFailure(runtime.state)
            return false
        }
        if localTurnRecorded { localTurnRecorded = false; return true }
        conversationTurns.append(image == nil ? text : "(I showed you a picture.) \(text)")
        if conversationTurns.count > 100 { conversationTurns.removeFirst() }
        return true
    }
    static func runtimeSendFailure(_ state: RuntimeState) -> String {
        let cause = switch state {
        case .stopped: "this Mac's runtime is stopped"
        case .error: "this Mac's runtime stopped with an error"
        case .running: "this Mac's runtime did not accept it"
        }
        return "Message not sent — \(cause). See Connections & Advanced in Settings."
    }
    /// Runtime/Face installs the actual synchronous playback stop before speaking.
    var stopFacePlayback: (() -> Void)?
    func finishSpeechInput(operation: UInt64) { ptt.complete(operation: operation, state: .thinking) }
    var state: AppState {
        talkState == .idle ? machine.state : talkState
    }

    /// Closing the reply bubble silences any active spoken playback without disturbing mic capture.
    func stopSpeakingReply() {
        realtimeVoice?.interruptReply()
        faceHost.silenceReply()
        if ptt.state == .speaking { _ = ptt.complete(operation: ptt.operationID, state: .speaking) }
    }

    /// Install the capture fence even in isolated shells, without starting audio or hotkeys.
    private func configurePlaybackInterruption() {
        ptt.stopPlayback = { [weak self] in
            self?.cancelHubConversation()
            self?.realtimeVoice?.interrupt()
            self?.runtime.cancelOutput(); self?.stopFacePlayback?(); self?.stopFacePlayback = nil
        }
    }

    func configureTalk() {
        guard !testing, !headlessRoomHost, !runtime.isTerminating else { return }
        if UserDefaults.standard.object(forKey: "talkKeyCode") != nil {
            keySource.keyCode = UserDefaults.standard.integer(forKey: "talkKeyCode")
            keySource.modifiers = UInt64(UserDefaults.standard.integer(forKey: "talkModifiers"))
        }
        updateHotkeyName()
        keySource.onRecorded = { [weak self] code, modifiers in
            guard let self else { return }
            keySource.keyCode = code; keySource.modifiers = modifiers
            UserDefaults.standard.set(code, forKey: "talkKeyCode")
            UserDefaults.standard.set(Int(modifiers), forKey: "talkModifiers")
            recordingKey = false; updateHotkeyName()
        }
        ptt.mode = toggleMode ? .toggle : .hold
        ptt.routeToPermissions = { [weak self] in self?.routePermissions?() }
        ptt.permissionProvider = {
            PermissionSnapshot(
                microphone: .microphone(rawValue: AVCaptureDevice.authorizationStatus(for: .audio).rawValue),
                inputMonitoring: .inputMonitoring(granted: CGPreflightListenEventAccess()))
        }
        ptt.willStartCapture = { [weak self] in
            self?.pttFocusSeq = self?.foregroundObserver.snapshot?.seq
            self?.replies.presenter.clear()
            // A new press is a new attempt: if the microphone fails again, say so again.
            if self?.talkState == .error { self?.talkState = .idle }
            self?.onTalkWillStart?()
        }
        ptt.playStartSound = { [weak self] in if self?.startSound == true { self?.cues.play(.start) } }
        ptt.onChange = { [weak self] in
            guard let self else { return }
            if startSound && ptt.state != talkState {
                if ptt.state == .thinking && talkState == .listening { cues.play(.submit) }
                if ptt.state == .error { cues.play(.error) }
            }
            if ptt.state == .listening && talkState != .listening { voiceTurn.turnStarted() }
            if ptt.state == .error && talkState != .error { replies.presenter.notice(VoiceNotices.microphone) }
            realtimeVoice?.stateChanged()
            talkState = ptt.state; level = ptt.inputLevel; elapsed = ptt.elapsed
            onTalkChange?()
        }
        ptt.permissions = permissions
        ptt.start(routingIfRefused: false)
        configureRuntime()
        if realtimeVoice == nil { realtimeVoice = AppRealtimeVoice(shell: self) }
    }
    func recordHotkey() {
        recordingKey.toggle(); keySource.recording = recordingKey
    }
    /// A shortcut is recorded only from the keys typed into the Voice tab of Settings.
    static func mayRecordHotkey(appIsActive: Bool, keyWindow: String?, tab: SettingsTab) -> Bool {
        appIsActive && keyWindow == "softmax.settings" && tab == .voice
    }
    private func observeHotkeyRecording() {
        keySource.mayRecord = { [weak self] in
            guard let self else { return false }
            return Self.mayRecordHotkey(appIsActive: NSApp.isActive,
                                        keyWindow: NSApp.keyWindow?.identifier?.rawValue, tab: selectedTab)
        }
        keySource.onRecordingCancelled = { [weak self] in self?.recordingKey = false }
        let center = NotificationCenter.default
        hotkeyRecordingSubscription = center.publisher(for: NSApplication.didResignActiveNotification)
            .merge(with: center.publisher(for: NSWindow.didResignKeyNotification)
                .merge(with: center.publisher(for: NSWindow.willCloseNotification))
                .filter { ($0.object as? NSWindow)?.identifier?.rawValue == "softmax.settings" })
            .sink { [weak self] _ in self?.keySource.cancelRecording() }
    }
    func resetHotkey() {
        keySource.recording = false; recordingKey = false
        ptt.cancel(); keySource.keyCode = 61; keySource.modifiers = 0
        UserDefaults.standard.removeObject(forKey: "talkKeyCode")
        UserDefaults.standard.removeObject(forKey: "talkModifiers")
        updateHotkeyName()
    }
    private func updateHotkeyName() {
        hotkeyName = HotkeyName.describe(keyCode: keySource.keyCode, modifiers: keySource.modifiers)
    }
    @Published var orbEnabled: Bool = false {
        didSet { if !testing { orbPreferences.isEnabled = orbEnabled } }
    }
    @Published var overlayVisible: Bool = false
    lazy var screenAdapter = ScreenCaptureAdapter()
    /// Read-only mirror of the adapter's opt-in for the synchronous Console builder.
    /// The adapter stays the source of truth; this never authorizes capture.
    @Published private(set) var screenCaptureEnabled = false
    private var screenCaptureObservation: Task<Void, Never>?
    func observeScreenCapture() {
        guard screenCaptureObservation == nil else { return }
        let adapter = screenAdapter
        screenCaptureObservation = Task { [weak self] in
            for await enabled in await adapter.captureEnabledUpdates() {
                guard let self else { return }
                screenCaptureEnabled = enabled
            }
        }
    }
    private var overlayAdapterStorage: OverlayAdapter?
    var overlayAdapter: OverlayAdapter {
        if let existing = overlayAdapterStorage { return existing }
        // Register every overlay panel's window number with the screen-capture
        // exclusion registry so `screen.perception` never sees our own overlay,
        // matching CommandPalette / FacePanel / OrbOverlay registration.
        let manager = OverlayWindowManager(onWindowNumberChanged: { windowNumber, registered in
            if registered {
                SoftmaxWindowExclusionRegistry.shared.register(windowNumber: windowNumber)
            } else {
                SoftmaxWindowExclusionRegistry.shared.unregister(windowNumber: windowNumber)
            }
        })
        let adapter = OverlayAdapter(windowManager: manager)
        adapter.cardStore.style = { .softmax() }
        adapter.onDrawingCue = { [weak self] in
            guard let self, !self.testing, self.talkState != .speaking, self.talkState != .listening else { return }
            self.drawingCues.play(.drawing)
        }

        adapter.onVisibilityChanged = { [weak self] visible in
            if self?.overlayVisible != visible { self?.overlayVisible = visible }
        }
        overlayAdapterStorage = adapter
        return adapter
    }
    func shutdownOverlayIfInitialized() {
        screenAnnotations.clear(); overlayAdapterStorage?.shutdown()
        overlayVisible = false
    }
    // Browser bridge (S4a): constructed lazily; the private socket/token exist only after the
    // app pairs with an installed browser, or the person turns one on in Settings.
    private var browserServiceStorage: BrowserBridgeService?
    private var browserConnectionSubscription: AnyCancellable?
    private var browserUsabilitySubscription: AnyCancellable?
    private var browserEnabledSubscription: AnyCancellable?
    private var browserServerSubscription: AnyCancellable?
    private let testingBrowserService: BrowserBridgeService?
    var browserService: BrowserBridgeService {
        if let existing = browserServiceStorage { return existing }
        // Render the real controls in tests without reading/writing the person's
        // policy or ever installing a manifest / starting a socket.
        let service: BrowserBridgeService
        if let testingBrowserService {
            service = testingBrowserService
        } else if testing || headlessRoomHost {
            // UI-testing and headless adapter-host shells must never construct the
            // user's persistent browser policy or a connection-capable bridge.
            let name = "com.softmax.browser.settings-preview.\(UUID().uuidString)"
            let defaults = UserDefaults(suiteName: name)!
            defaults.removePersistentDomain(forName: name)
            service = BrowserBridgeService(store: BrowserPolicyStore(defaults: defaults), permitsConnections: false)
        } else {
            service = BrowserBridgeService(toolbarHandler: { [weak self] click in
                Task { @MainActor [weak self] in self?.browserToolbarClicked(click) }
            })
        }
        browserServiceStorage = service
        service.wholeTasksChanged = { [weak self] in self?.computerBridge?.refreshCatalog() }
        browserConnectionSubscription = service.connectedBundleIDChanges.sink { [weak self] _ in
            self?.objectWillChange.send()
            self?.extensionRecovery.dismiss()
            self?.permissionRecovery.dismiss()
            if self?.localBrowserScroll != nil { self?.cancelHubConversation() }
        }
        browserUsabilitySubscription = service.$usableBundleID.removeDuplicates().sink { [weak self] in
            self?.updateCompanionBrowser(bundleID: $0)
        }
        // Switching a browser on or off changes the status without a connection change.
        browserEnabledSubscription = service.$enabled.dropFirst().sink { [weak self] _ in
            self?.objectWillChange.send()
        }
        browserServerSubscription = service.$serverFailed.dropFirst().sink { [weak self] _ in
            self?.objectWillChange.send()
        }
        return service
    }
    /// Non-initializing read-only browser bridge state for Observability Console.
    private var browserBridgeState: BrowserSetupState {
        guard let service = browserServiceStorage else { return .off }
        let states = BrowserKind.allCases.map { service.setupState($0) }
        if states.contains(.connected) { return .connected }
        return states.contains(.waitingForExtension) ? .waitingForExtension : .off
    }
    var browserServiceCreated: Bool { browserServiceStorage != nil }
    var browserBridgeActive: Bool { browserBridgeState == .connected }
    var browserBridgeFailed: Bool { browserServiceStorage?.serverFailed == true }
    var browserBridgeStatusLabel: String {
        if browserBridgeFailed { return "bridge is off" }
        return switch browserBridgeState {
        case .off: "off"
        case .waitingForExtension: "waiting for the extension"
        case .connected: "connected"
        }
    }
    func pairOrResumeBrowsers() { if !testing && !headlessRoomHost { browserService.pairOrResume() } }
    /// Runtime Kill / app Kill: cancels every in-flight browser action and revokes consent state.
    func killBrowserIfInitialized() { browserServiceStorage?.kill() }
    func shutdownBrowserIfInitialized() { browserServiceStorage?.shutdown() }
    private let orbPreferences = OrbPreferences()
    private var updateSubscription: AnyCancellable?

    init(testing: Bool = ProcessInfo.processInfo.arguments.contains("--ui-testing"),
         testingHubConnection: HubConnection? = nil, testingRuntime: RuntimeHost? = nil,
         testingBrowserService: BrowserBridgeService? = nil) {
        precondition(testing || testingHubConnection == nil, "Hub fixtures require an isolated testing shell")
        precondition(testing || testingRuntime == nil, "Runtime fixtures require an isolated testing shell")
        precondition(testing || testingBrowserService == nil, "Browser fixtures require an isolated testing shell")
        self.testing = testing
        self.testingBrowserService = testingBrowserService
        runtime = testingRuntime ?? ShellModel.makeRuntime()
        headlessRoomHost = !testing && (UserDefaults.standard.bool(forKey: "headlessRoomHost") || ProcessInfo.processInfo.arguments.contains("--headless"))
        self.hubConnection = testingHubConnection
        machine = AppStateMachine(onboardingComplete: !testing && UserDefaults.standard.bool(forKey: "onboardingComplete"))
        if !testing {
            // One-time default migration: streaming cloud transcription replaces on-device speech.
            let defaults = UserDefaults.standard
            if !defaults.bool(forKey: "voiceRouteDefaultV2Migrated") {
                let stored = defaults.string(forKey: "voiceRoute")
                if stored == nil || stored == VoiceRoute.localMac.rawValue {
                    defaults.set(VoiceRoute.openaiRealtime.rawValue, forKey: "voiceRoute")
                }
                defaults.set(true, forKey: "voiceRouteDefaultV2Migrated")
            }
            let route = VoiceRoute(rawValue: defaults.string(forKey: "voiceRoute") ?? "") ?? .openaiRealtime
            preferredVoiceRoute = route; activeVoiceRoute = route
        }
        configurePlaybackInterruption()
        refreshPermissions()
        orbEnabled = !testing && !headlessRoomHost && orbPreferences.isEnabled
        observeHotkeyRecording()
        updateSubscription = updates.objectWillChange.sink { [weak self] _ in self?.objectWillChange.send() }
        pluginsSubscription = plugins.objectWillChange.sink { [weak self] _ in self?.objectWillChange.send() }
        if let testingHubConnection, testingHubConnection.onConversation == nil {
            testingHubConnection.onConversation = { [weak self] event in
                guard let self else { return }
                if case .presenceUpdate(_, let activeApp, let badge, let pendingUpdates) = event {
                    self.applyHubPresenceUpdate(activeApp: activeApp, badge: badge, pendingUpdates: pendingUpdates)
                } else { self.receiveHubTurnEvent(event) }
            }
        }
        updates.start(audioIsActive: { [weak self] in self?.updateAudioIsActive == true },
                      turnIsActive: { [weak self] in self?.turnIsActive == true },
                      inUse: { [weak self] in self?.isInUse == true })
    }

    func refreshPermissions() {
        guard !testing else { return }
        permissions = PermissionSnapshot(
            microphone: .microphone(rawValue: AVCaptureDevice.authorizationStatus(for: .audio).rawValue),
            inputMonitoring: .inputMonitoring(granted: CGPreflightListenEventAccess()))
        settingsConsent = (accessibility: AXIsProcessTrusted() ? "granted" : "notGranted",
                           screenRecording: LiveScreenRecordingPermissionProvider().hasPermission() ? "granted" : "notGranted")
        loginItem = LoginItemStatus(serviceRawValue: SMAppService.mainApp.status.rawValue)
        ptt.permissions = permissions
    }

    func requestMicrophone() async {
        try? await requestMicrophone(context: nil)
    }
    /// Native user command only; adapter grants never imply macOS consent.
    func requestMicrophone(context: ControlRegistry.EffectContext?) async throws {
        guard context == nil else { throw ControlRegistryFailure.unsupported }
        guard !testing else { throw ControlRegistryFailure.unavailable }
        if AVCaptureDevice.authorizationStatus(for: .audio) == .notDetermined {
            let granted: Bool = try await withCheckedThrowingContinuation { continuation in
                let request = {
                    AVCaptureDevice.requestAccess(for: .audio) { allowed in continuation.resume(returning: allowed) }
                }
                do {
                    if let context { try context.perform(request) } else { request() }
                } catch { continuation.resume(throwing: error) }
            }
            if let context { try context.perform { refreshPermissions() } } else { refreshPermissions() }
            guard granted else { throw ControlRegistryFailure.permissionDenied }
        } else {
            if let context { try context.perform { refreshPermissions() } } else { refreshPermissions() }
            guard AVCaptureDevice.authorizationStatus(for: .audio) == .authorized else { throw ControlRegistryFailure.permissionDenied }
        }
    }

    func setLoginItem(enabled: Bool) {
        guard !testing else { return }
        do {
            if enabled { try SMAppService.mainApp.register() }
            else { try SMAppService.mainApp.unregister() }
            message = nil
        } catch {
            message = "Launch at login: \(error.localizedDescription)"
        }
        refreshPermissions()
    }

    func finishOnboarding() {
        if !testing { UserDefaults.standard.set(true, forKey: "onboardingComplete") }
        machine.send(.finishOnboarding)
        configureTalk()
    }

    func openPrivacy(_ pane: String) {
        NativePrivacySettings.open(pane, testing: testing, requestAccess: { self.requestInputMonitoring() })
    }
}
