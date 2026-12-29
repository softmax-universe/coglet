import AppKit
import SoftmaxCore

/// NSWorkspace-backed `AppLaunching`. Only resolved, installed `.app` bundles found by
/// the scan are ever opened; spoken text never becomes a path.
@MainActor final class WorkspaceAppLauncher: AppLaunching {
    private let workspace: NSWorkspace
    /// The application folders and Steam are cached apart: a slow or unmounted Steam library
    /// must never hold up the main actor or an ordinary app. `inventory` is their merge.
    private var cache: [InstalledApp] = []
    private var steamCache: [InstalledApp] = []
    private var inventory: [InstalledApp] = []
    private var nextScan: ContinuousClock.Instant?
    private var nextSteamScan: ContinuousClock.Instant?
    private(set) var isScanningSteam = false

    private(set) var isScanning = false
    private let scanApps: @Sendable () -> [InstalledApp]
    private let opener: (@MainActor (URL) async -> Bool)?
    private let scanSteamApps: @Sendable () -> [InstalledApp]

    /// Warms the cache off the main actor so the first "open X" never stalls the voice turn.
    /// `scan` and `opener` are test seams; without an opener NSWorkspace opens the bundle.
    init(workspace: NSWorkspace = .shared,
         scan: @escaping @Sendable () -> [InstalledApp] = { WorkspaceAppLauncher.scan() },
         opener: (@MainActor (URL) async -> Bool)? = nil,
         scanSteam: @escaping @Sendable () -> [InstalledApp] = { SteamAppInventory.scan() }) {
        self.workspace = workspace
        self.scanApps = scan
        self.opener = opener
        self.scanSteamApps = scanSteam
        refresh()
        refreshSteam()
    }

    /// Returns the cached inventory immediately; a stale cache is refreshed in the background
    /// (the directory enumeration never runs on the main actor). Only a cold first call, before
    /// the startup warm-up finishes, scans the application folders inline so a very early command
    /// still resolves. Steam is only ever read in the background.
    func installedApps() -> [InstalledApp] {
        if nextScan == nil { apply(scanApps()) }
        else if let nextScan, ContinuousClock.now >= nextScan { refresh() }
        if let nextSteamScan, ContinuousClock.now >= nextSteamScan { refreshSteam() }
        return inventory
    }

    /// Waits, without blocking the main actor, for the first Steam scan. False when it is still
    /// running after two seconds.
    func completeInventory() async -> Bool {
        for _ in 0..<200 where nextSteamScan == nil {
            do { try await Task.sleep(for: .milliseconds(10)) } catch { break }
        }
        return nextSteamScan != nil
    }

    private func refreshSteam() {
        guard !isScanningSteam else { return }
        isScanningSteam = true
        let scan = scanSteamApps
        Task.detached(priority: .utility) { [weak self] in
            let apps = scan()
            await MainActor.run { self?.finishSteamRefresh(apps) }
        }
    }

    private func finishSteamRefresh(_ apps: [InstalledApp]) {
        isScanningSteam = false
        steamCache = apps
        nextSteamScan = ContinuousClock.now.advanced(by: .seconds(30))
        merge()
    }

    private func merge() {
        guard !steamCache.isEmpty else { inventory = cache; return }
        var found = Dictionary(cache.map { ($0.bundleID, $0) }, uniquingKeysWith: { first, _ in first })
        for app in steamCache { found[app.bundleID] = app }
        inventory = found.values.sorted { ($0.name.lowercased(), $0.bundleID) < ($1.name.lowercased(), $1.bundleID) }
    }

    private func apply(_ apps: [InstalledApp]) {
        cache = apps
        nextScan = ContinuousClock.now.advanced(by: .seconds(30))
        merge()
    }

    private func refresh() {
        guard !isScanning else { return }
        isScanning = true
        let cold = nextScan == nil, scan = scanApps
        Task.detached(priority: .utility) { [weak self] in
            let apps = scan()
            await MainActor.run { self?.finishRefresh(apps, cold: cold) }
        }
    }

    private func finishRefresh(_ apps: [InstalledApp], cold: Bool) {
        isScanning = false
        // An early command scanned inline while the warm-up was under way: its result is newer.
        if cold, nextScan != nil { return }
        apply(apps)
    }

    /// LaunchServices lookup for apps outside the scanned folders (e.g. a dev build). The URL
    /// is accepted only if it is an `.app` bundle whose own bundle id equals the one asked for.
    func lookUpApp(bundleID: String) -> InstalledApp? {
        guard let url = workspace.urlForApplication(withBundleIdentifier: bundleID) else { return nil }
        return Self.installedApp(at: url, expecting: bundleID)
    }

    nonisolated static func installedApp(at url: URL, expecting expected: String? = nil) -> InstalledApp? {
        guard url.pathExtension.lowercased() == "app", let bundle = Bundle(url: url),
              let id = bundle.bundleIdentifier, !id.isEmpty, id.utf8.count <= 256,
              !id.hasPrefix("com.softmax.app"), expected == nil || id == expected else { return nil }
        let name = bundle.object(forInfoDictionaryKey: "CFBundleDisplayName") as? String
            ?? bundle.object(forInfoDictionaryKey: "CFBundleName") as? String
            ?? url.deletingPathExtension().lastPathComponent
        return InstalledApp(name: String(name.prefix(128)), bundleID: id, path: url.path)
    }

    func isRunning(bundleID: String) -> Bool { runningApp(bundleID) != nil }

    func activate(bundleID: String) -> Bool {
        guard let app = runningApp(bundleID) else { return false }
        AppLaunchDispatch.observer?()
        return app.activate()
    }

    func launch(_ app: InstalledApp) async -> Bool {
        await launchOutcome(app) == .launched
    }

    func launchOutcome(_ app: InstalledApp) async -> AppLaunchOutcome {
        let url = URL(fileURLWithPath: app.path, isDirectory: true)
        guard url.pathExtension.lowercased() == "app", Bundle(url: url)?.bundleIdentifier == app.bundleID else { return .notFound }
        if let id = app.steamAppID {
            // Re-read Steam metadata before using a stored ID. Never form a URL from a name,
            // arbitrary path, or unvalidated caller-supplied Steam identifier.
            let scanSteam = scanSteamApps
            let inventory = await Task.detached(priority: .utility) { scanSteam() }.value
            guard !id.isEmpty, id.count <= 10, id.utf8.allSatisfy({ (48...57).contains($0) }),
                  inventory.contains(app),
                  let steamURL = URL(string: "steam://rungameid/\(id)") else { return .notFound }
            if let opener {
                AppLaunchDispatch.observer?()
                return await opener(steamURL) ? .launched : .failed
            }
            guard let steam = workspace.urlForApplication(withBundleIdentifier: "com.valvesoftware.steam") else { return .failed }
            AppLaunchDispatch.observer?()
            do {
                _ = try await workspace.open([steamURL], withApplicationAt: steam, configuration: NSWorkspace.OpenConfiguration())
                return .launched
            } catch { return AppLaunchOutcome.failure(error as NSError) }
        }
        AppLaunchDispatch.observer?()
        if let opener { return await opener(url) ? .launched : .failed }
        let configuration = NSWorkspace.OpenConfiguration()
        configuration.activates = true
        do { _ = try await workspace.openApplication(at: url, configuration: configuration); return .launched }
        catch { return AppLaunchOutcome.failure(error as NSError) }
    }

    private func runningApp(_ bundleID: String) -> NSRunningApplication? {
        NSRunningApplication.runningApplications(withBundleIdentifier: bundleID).first { !$0.isTerminated }
    }

    /// The application roots. Steam libraries are scanned apart, see `refreshSteam`.
    nonisolated static func scan() -> [InstalledApp] {
        let roots = [URL(fileURLWithPath: "/Applications"), URL(fileURLWithPath: "/System/Applications"),
                     URL(fileURLWithPath: "/System/Library/CoreServices"),
                     FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent("Applications")]
        var found: [String: InstalledApp] = [:]
        for root in roots {
            guard let contents = FileManager.default.enumerator(at: root, includingPropertiesForKeys: [.isPackageKey],
                options: [.skipsHiddenFiles, .skipsPackageDescendants]) else { continue }
            for case let url as URL in contents.prefix(4096) where url.pathExtension.lowercased() == "app" {
                guard let bundle = Bundle(url: url), let id = bundle.bundleIdentifier, !id.isEmpty, id.utf8.count <= 256,
                      !id.hasPrefix("com.softmax.app"), found[id] == nil else { continue }
                let name = bundle.object(forInfoDictionaryKey: "CFBundleDisplayName") as? String
                    ?? bundle.object(forInfoDictionaryKey: "CFBundleName") as? String
                    ?? url.deletingPathExtension().lastPathComponent
                found[id] = InstalledApp(name: String(name.prefix(128)), bundleID: id, path: url.path)
            }
        }
        return found.values.sorted { ($0.name.lowercased(), $0.bundleID) < ($1.name.lowercased(), $1.bundleID) }
    }
}

extension ShellModel {
    /// Creating the shared launcher starts its background scan, so the first command need not wait.
    func warmAppInventory() { _ = appLauncher ?? defaultAppLauncher }

    func makeVoiceCommandRouter() -> VoiceCommandRouter {
        let router = VoiceCommandRouter(registry: plugins)
        router.register(AppLauncherCore(launcher: appLauncher ?? defaultAppLauncher))
        // Registered after the launcher: "connect to" / "screen share" verbs never overlap its verbs.
        registerScreenSharing(on: router)
        return router
    }

    /// Records a locally handled turn: the user's words plus a short confirmation, shown in the
    /// conversation like any other turn but never delivered to the hub. Plays the existing cue.
    func recordLocalTurn(_ text: String, source: ConversationSource, reply: String, succeeded: Bool) {
        // This is the single owner of the user-text append for locally handled turns, so voice and
        // typed input both record [user text, reply]. `submitText` consults `localTurnRecorded`.
        conversationTurns.append(text)
        conversationTurns.append(reply)
        localTurnRecorded = true
        if conversationTurns.count > 100 { conversationTurns.removeFirst(conversationTurns.count - 100) }
        localReply = reply
        if succeeded {
            let turn = UUID().uuidString
            replies.presenter.set(reply, chunk: 0, turn: turn)
            replies.presenter.finish(turn)
        } else {
            // Nothing speaks a local answer, so a failure shows whatever the reply choices are.
            // A notice keeps a reply already on screen; this answer replaces one that came in meanwhile.
            replies.presenter.clear()
            replies.presenter.notice(reply)
        }
        cues.play(succeeded ? .submit : .error)
    }
}
