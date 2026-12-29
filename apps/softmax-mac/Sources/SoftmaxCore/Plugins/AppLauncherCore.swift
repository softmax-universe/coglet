import Foundation

/// Seam over the system: app inventory and launch/activate. AppKit lives only in the app target.
@MainActor public protocol AppLaunching: AnyObject {
    /// Installed `.app` bundles (display name, bundle id, path).
    func installedApps() -> [InstalledApp]
    /// Gives an inventory that is still being read a short time to finish, without blocking.
    /// False when `installedApps()` may still be missing apps.
    func completeInventory() async -> Bool
    /// Asks the system (LaunchServices) for the app with this bundle id, for apps installed
    /// outside the scanned folders. Must only return a `.app` bundle whose own bundle id equals
    /// `bundleID`; nil when unknown. Used for alias bundle ids only, never for fuzzy matches.
    func lookUpApp(bundleID: String) -> InstalledApp?
    /// True when an app with this bundle id is currently running.
    func isRunning(bundleID: String) -> Bool
    /// Brings a running app to the front. Returns false if it could not.
    func activate(bundleID: String) -> Bool
    /// Launches the resolved installed bundle with activation. Returns false on failure.
    func launch(_ app: InstalledApp) async -> Bool
    func launchOutcome(_ app: InstalledApp) async -> AppLaunchOutcome
}

public extension AppLaunching {
    /// Default: the inventory is complete as soon as it is asked for.
    func completeInventory() async -> Bool { true }

    func launchOutcome(_ app: InstalledApp) async -> AppLaunchOutcome {
        await launch(app) ? .launched : .failed
    }

    /// Default: no system lookup (only the scanned inventory is searched).
    func lookUpApp(bundleID: String) -> InstalledApp? { nil }
}

/// Tells the caller of a launch when a validated app is handed to macOS. That is a dispatch, not a
/// finished launch or a visible window, and it carries no app name or path. It is task-local, so a
/// launch is only counted for the request it belongs to.
public enum AppLaunchDispatch {
    @TaskLocal public static var observer: (@MainActor @Sendable () -> Void)?
}

/// Voice command plugin `app-launcher`: "run Minecraft", "open Safari", "launch Xcode".
/// Deterministic and conservative; anything it does not recognise goes to the hub.
@MainActor public final class AppLauncherCore: VoiceCommandPlugin {
    public nonisolated static let pluginID = "voice.app-launcher"
    public nonisolated static let descriptor = PluginDescriptor(
        id: AppLauncherCore.pluginID, name: "Voice app launching",
        summary: "Say \"open Safari\" or \"run Minecraft\" to launch an installed app on this Mac.",
        kinds: [.voiceCommand])
    public var descriptor: PluginDescriptor { Self.descriptor }
    private let launcher: AppLaunching
    private let resolver: AppNameResolver

    public init(launcher: AppLaunching, resolver: AppNameResolver = AppNameResolver()) {
        self.launcher = launcher; self.resolver = resolver
    }

    public func activate() {}
    public func deactivate() {}

    /// Matches only when the utterance is short, starts with a launch verb, and the
    /// target resolves to exactly one installed app. Ambiguous matches are reported
    /// (not launched) so the user is asked which one; unknown apps fall through.
    public func match(_ utterance: String) -> VoiceCommandMatch? {
        guard let target = VoiceCommandPrefilter.target(of: utterance) else { return nil }
        switch resolver.resolve(target, in: launcher.installedApps(), lookup: { [launcher] in launcher.lookUpApp(bundleID: $0) }) {
        case .app(let app): return VoiceCommandMatch(pluginID: descriptor.id, payload: "app\u{1F}" + app.bundleID)
        case .ambiguous(let apps):
            return VoiceCommandMatch(pluginID: descriptor.id,
                                     payload: "ambiguous\u{1F}" + apps.map(\.name).joined(separator: "\u{1F}"))
        case .notFound: return nil
        }
    }

    public func perform(_ match: VoiceCommandMatch) async -> VoiceCommandResult {
        let parts = match.payload.components(separatedBy: "\u{1F}")
        guard let kind = parts.first else { return .init(reply: "I couldn't do that.", succeeded: false) }
        if kind == "ambiguous" {
            let names = Array(parts.dropFirst())
            let list = names.count == 2 ? "\(names[0]) and \(names[1])"
                : names.dropLast().joined(separator: ", ") + ", and " + (names.last ?? "")
            return .init(reply: "I found \(list) \u{2014} which one?", succeeded: false)
        }
        guard kind == "app", parts.count == 2,
              let app = launcher.installedApps().first(where: { $0.bundleID == parts[1] })
                ?? launcher.lookUpApp(bundleID: parts[1]).flatMap({ $0.bundleID == parts[1] ? $0 : nil }) else {
            return .init(reply: "I couldn't find that app.", succeeded: false)
        }
        if launcher.isRunning(bundleID: app.bundleID), launcher.activate(bundleID: app.bundleID) {
            return .init(reply: "Switching to \(app.name)", succeeded: true)
        }
        let outcome = await launcher.launchOutcome(app)
        if outcome == .launched { return .init(reply: "Opening \(app.name)", succeeded: true) }
        return .init(reply: outcome.explanation, succeeded: false)
    }
}

/// The `apps.launch` agent tool: installed apps only, never a path.
extension AppLauncherCore {
    public nonisolated static let launchTool = "apps.launch"
    static let maxCandidates = 5

    static func toolSet(launcher: @escaping () -> AppLaunching, resolver: AppNameResolver) -> PluginToolSet {
        PluginToolSet(pluginID: pluginID, tools: [
            PluginTool(
                name: launchTool, description: "Open or switch to an installed Mac app by name.",
                properties: ["name": PluginTool.string(AgentToolArguments.maxNameBytes)], required: ["name"],
                perform: { await Self.launch(try AgentToolArguments.name($0, key: "name"), with: launcher(), resolver: resolver) })
        ])
    }

    private static func launch(_ name: String, with launcher: AppLaunching, resolver: AppNameResolver) async -> [String: Any] {
        let spoken = VoiceCommandPrefilter.words(name)
        var inventory = launcher.installedApps()
        var resolution = resolver.resolve(spoken, in: inventory, lookup: { launcher.lookUpApp(bundleID: $0) })
        var complete = true
        if case .notFound = resolution {
            complete = await launcher.completeInventory()
            inventory = launcher.installedApps()
            resolution = resolver.resolve(spoken, in: inventory, lookup: { launcher.lookUpApp(bundleID: $0) })
        }
        switch resolution {
        case .notFound:
            return ["error": "NotFound",
                    "message": complete ? AppLaunchOutcome.notFound.explanation
                        : "I haven't found that app, but I'm still reading your Steam libraries. Try again in a moment.",
                    "candidates": resolver.suggestions(for: name, in: inventory)]
        case .ambiguous(let apps):
            return ["error": "Ambiguous", "message": "More than one installed app matches. Ask which one to open; nothing was launched.", "candidates": Array(apps.prefix(maxCandidates).map(\.name))]
        case .app(let app):
            if launcher.isRunning(bundleID: app.bundleID), launcher.activate(bundleID: app.bundleID) {
                return ["launched": app.name, "activated": true]
            }
            let outcome = await launcher.launchOutcome(app)
            return outcome == .launched ? ["launched": app.name] : ["error": outcome.error, "message": outcome.explanation]
        }
    }
}
