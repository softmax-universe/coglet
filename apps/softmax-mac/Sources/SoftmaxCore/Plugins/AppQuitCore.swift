import Foundation

/// A snapshot of one running process, not an installed-app lookup.
public struct QuitApp: Sendable {
    public let app: InstalledApp
    public let pid: Int32
    public let regular: Bool
    public let protected: Bool
    public init(app: InstalledApp, pid: Int32, regular: Bool = true, protected: Bool = false) {
        self.app = app; self.pid = pid; self.regular = regular; self.protected = protected
    }
}

/// The native implementation must recheck identity and exclusions before requesting termination.
@MainActor public protocol AppQuitting: AnyObject {
    func runningApps() -> [QuitApp]
    func terminate(_ app: QuitApp) -> Bool
    func isRunning(_ app: QuitApp) -> Bool
    func waitForExit(_ app: QuitApp) async
}

/// Normal, cooperative quit only. A pending save dialog is not success.
@MainActor public final class AppQuitCore {
    public nonisolated static let quitTool = "apps.quit"
    private let controller: AppQuitting
    private let resolver: AppNameResolver
    public init(controller: AppQuitting, resolver: AppNameResolver = AppNameResolver()) {
        self.controller = controller; self.resolver = resolver
    }

    public var toolSet: PluginToolSet {
        PluginToolSet(pluginID: SystemVolumeCore.pluginID, tools: [PluginTool(
            name: Self.quitTool,
            description: "Ask a running Mac app to quit normally by name. It may ask about unsaved work. Never forces a quit. Softmax, Finder and system processes cannot be quit.",
            properties: ["name": PluginTool.string(AgentToolArguments.maxNameBytes)], required: ["name"],
            perform: { try await self.quit($0) })])
    }

    public func quit(_ args: [String: Any]) async throws -> [String: Any] {
        let name = try AgentToolArguments.name(args, key: "name")
        guard !Task.isCancelled else { return ["error": "Unavailable"] }
        let running = controller.runningApps()
        // Resolve among regular running apps only; no LaunchServices fallback or launch.
        let regular = running.filter(\.regular)
        switch resolver.resolve(VoiceCommandPrefilter.words(name), in: regular.map(\.app)) {
        case .notFound: return ["error": "NotRunning"]
        case .ambiguous(let apps): return ["error": "Ambiguous", "candidates": apps.map(\.name)]
        case .app(let app):
            let matches = regular.filter { $0.app.bundleID == app.bundleID }
            guard matches.count == 1, let target = matches.first else {
                return ["error": "Ambiguous", "candidates": matches.map { $0.app.name }]
            }
            guard !target.protected, !["com.apple.finder", "com.softmax.app", "com.softmax.app.proof"].contains(target.app.bundleID) else { return ["error": "Denied"] }
            guard controller.isRunning(target) else { return ["error": "NotRunning"] }
            guard controller.terminate(target) else { return ["error": "Refused"] }
            await controller.waitForExit(target)
            guard !Task.isCancelled else { return ["error": "Unavailable"] }
            if controller.isRunning(target) {
                return ["error": "StillRunning", "note": "The app may be asking about unsaved work. It was not forced to quit."]
            }
            return ["quit": app.name]
        }
    }
}
