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
    lazy var faceHost = FaceHost(shell: self)
    lazy var replies: ReplyController = makeReplyController()
    lazy var browserTurnTools = BrowserTurnTools(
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
        }
    )
    /// Speech hints for `recognizer` alone: no online route may get them.
    var projectNames = ProjectNames()
    lazy var recognizer: LocalSpeechInput = LocalSpeechInput { [weak self] in self?.projectNames.all ?? [] }
    var realtimeVoice: AppRealtimeVoice?
    let foregroundObserver = ForegroundAppObserver()
    let screenContext = ScreenContextObserver()
    let cogentConnection = CogentConnection()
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
                let supervisor = CogentHubSupervisor(executable: Bundle.main.bundleURL.appendingPathComponent("Contents/Helpers/coglet-hub"), root: root)
                supervisor.paired = { [weak self, weak connection] pairing in
                    connection?.setLocalManagedPairing(pairing)
                    if pairing == nil { self?.computerBridge?.stop(); self?.setComputerBridgeRegistered(false) }
                    self?.reconcileHubRuntime(force: true)
                }
                localHubSupervisor = supervisor
                let toolSnapshot = agentToolSnapshot
                observeAgentToolPlugins()
                computerBridge = ComputerDomainBridge(pluginCatalog: { .init(value: toolSnapshot.load()) },
                                                      wholeBrowserTasks: { BrowserPolicyStore().wholeTasks }) { [weak self] call in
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
    var localScrollContext: ((ConversationSource, UInt64) -> Bool)?
    /// Typed entry point for other plugins / voice commands: `shell.displaySurfaces.open(...)`.
    /// Enablement follows the `display-surfaces` plugin (default on); disabling closes every surface.
    let displaySurfaceHost = AppKitDisplaySurfaceHost()
    lazy var displaySurfaces: DisplaySurfaceManager = {
        let host = displaySurfaceHost
        let manager = DisplaySurfaceManager(host: host)
        host.policyProvider = { [unowned manager] in manager.policy }
        return manager
    }()
    private lazy var displaySurfacesPlugin: DisplaySurfacesPlugin = DisplaySurfacesPlugin(manager: displaySurfaces)
    /// Registers the built-in display-surfaces plugin; it activates only while enabled.
    func configureDisplaySurfaces() {
        plugins.register(displaySurfacesPlugin)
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
    private func makeAccounts() -> ConnectedAccounts {
        ConnectedAccounts(ask: { [weak self] service, action in
            guard let self, !self.testing, let root = self.localHubSupervisor?.root else { return .failed }
            return await HubAccounts.ask(service, action, root: root)
        }, open: { NSWorkspace.shared.open($0) })
    }
    /// Agent-facing plugin tools (display.*, apps.launch, screen_share.connect, music.*, system.volume, system.battery_disk, reminders.*, calendar.events, slack.search, github.notifications, gmail.search, clipboard.write, files.find), gated per plugin.
