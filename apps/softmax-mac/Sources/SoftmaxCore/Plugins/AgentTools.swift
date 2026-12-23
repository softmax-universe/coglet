import Foundation

/// Plugin tools offered to the hub's Computer planner (`display.*`, `apps.launch`,
/// `screen_share.connect`, `claude_code.*`). They are deliberately *not* in the frozen surface catalog
/// (`apps/softmax-mac/Surface/catalog.v1.*`): arguments are checked by `AgentToolArguments`
/// (closed objects, types, byte limits) before any native effect, and a tool is offered only
/// while its plugin is enabled. See docs/design/softmax-mac-plugins.md ("Agent tools").
public enum AgentToolName {
    public static let displayShow = "display.show"
    public static let displayClose = "display.close"
    public static let displayList = "display.list"
    public static let appsLaunch = "apps.launch"
    public static let screenShareConnect = "screen_share.connect"
    public static let claudeCodeFolders = "claude_code.folders"
    public static let claudeCodeSend = "claude_code.send"
    public static let claudeCodeResult = "claude_code.result"
    public static let claudeCodeCancel = "claude_code.cancel"
    public static let all: [String] = [displayShow, displayClose, displayList, appsLaunch, screenShareConnect,
                                       claudeCodeFolders, claudeCodeSend, claudeCodeResult, claudeCodeCancel]
    public static func handles(_ name: String) -> Bool { all.contains(name) }
}

/// Strict, dependency-free validation of a tool call's JSON arguments.
public enum AgentToolArguments {
    public static let maxURLBytes = 8192
    public static let maxTitleBytes = 200
    public static let maxNameBytes = 200
    public static let maxIDBytes = 64
    public static let kinds: Set<String> = ["image", "movie", "web"]

    public enum Failure: Error, Equatable { case invalid }

    /// Rejects unknown keys, missing required keys, non-strings and over-long values.
    /// Returns the validated string values.
    static func strings(_ args: [String: Any], required: [String: Int], optional: [String: Int] = [:]) throws -> [String: String] {
        let allowed = Set(required.keys).union(optional.keys)
        guard Set(args.keys).isSubset(of: allowed) else { throw Failure.invalid }
        var out: [String: String] = [:]
        for (key, limit) in required.merging(optional, uniquingKeysWith: { first, _ in first }) {
            guard let raw = args[key] else {
                if required[key] != nil { throw Failure.invalid }
                continue
            }
            guard let value = raw as? String, !(raw is NSNumber), value.utf8.count <= limit else { throw Failure.invalid }
            out[key] = value
        }
        for key in required.keys where (out[key] ?? "").trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { throw Failure.invalid }
        return out
    }

    public struct Show: Equatable { public let kind: String; public let url: String; public let title: String?; public let replaceID: String? }

    public static func show(_ args: [String: Any]) throws -> Show {
        let v = try strings(args, required: ["kind": 16, "url": maxURLBytes],
                            optional: ["title": maxTitleBytes, "replace_id": maxIDBytes])
        guard let kind = v["kind"], kinds.contains(kind), let url = v["url"] else { throw Failure.invalid }
        return Show(kind: kind, url: url, title: v["title"], replaceID: v["replace_id"])
    }

    public static func close(_ args: [String: Any]) throws -> String? {
        guard Set(args.keys).isSubset(of: ["id"]) else { throw Failure.invalid }
        guard let raw = args["id"] else { return nil }
        guard let id = raw as? String, !(raw is NSNumber), !id.isEmpty, id.utf8.count <= maxIDBytes else { throw Failure.invalid }
        return id
    }

    public struct ClaudeCodeSend: Equatable { public let folder: String; public let text: String; public let startsNew: Bool }

    @MainActor public static func claudeCodeSend(_ args: [String: Any]) throws -> ClaudeCodeSend {
        let v = try strings(args, required: ["folder": maxNameBytes, "text": ClaudeCodeSurface.maxTextBytes],
                            optional: ["conversation": 16])
        guard let folder = v["folder"], let text = v["text"],
              ["continue", "new"].contains(v["conversation"] ?? "continue") else { throw Failure.invalid }
        return ClaudeCodeSend(folder: folder.trimmingCharacters(in: .whitespacesAndNewlines), text: text,
                              startsNew: v["conversation"] == "new")
    }

    public static func empty(_ args: [String: Any]) throws { guard args.isEmpty else { throw Failure.invalid } }

    public static func name(_ args: [String: Any], key: String) throws -> String {
        guard let value = try strings(args, required: [key: maxNameBytes])[key] else { throw Failure.invalid }
        return value.trimmingCharacters(in: .whitespacesAndNewlines)
    }
}

/// JSON-schema catalog entries for the enabled plugins (the Mac registers these with the hub).
public enum AgentToolCatalog {
    private static func entry(_ name: String, _ description: String, _ properties: [String: Any], required: [String] = []) -> [String: Any] {
        ["name": name, "description": description,
         "parameters": ["type": "object", "properties": properties, "required": required, "additionalProperties": false] as [String: Any]]
    }
    private static func string(_ max: Int) -> [String: Any] { ["type": "string", "maxLength": max] }

    @MainActor public static func entries(displayEnabled: Bool, appLauncherEnabled: Bool, screenSharingEnabled: Bool,
                                          claudeCodeEnabled: Bool = false) -> [[String: Any]] {
        var tools: [[String: Any]] = []
        if displayEnabled {
            tools.append(entry(AgentToolName.displayShow,
                "Show an image, video or web page in a Softmax window. https URLs only (or http loopback).",
                ["kind": ["type": "string", "enum": ["image", "movie", "web"]] as [String: Any],
                 "url": string(AgentToolArguments.maxURLBytes), "title": string(AgentToolArguments.maxTitleBytes),
                 "replace_id": string(AgentToolArguments.maxIDBytes)], required: ["kind", "url"]))
            tools.append(entry(AgentToolName.displayClose,
                "Close one window opened by display_show, or all of them when id is omitted.",
                ["id": string(AgentToolArguments.maxIDBytes)]))
            tools.append(entry(AgentToolName.displayList, "List windows opened by display_show.", [:]))
        }
        if appLauncherEnabled {
            tools.append(entry(AgentToolName.appsLaunch, "Open or switch to an installed Mac app by name.",
                ["name": string(AgentToolArguments.maxNameBytes)], required: ["name"]))
        }
        if screenSharingEnabled {
            tools.append(entry(AgentToolName.screenShareConnect,
                "Open Screen Sharing to a saved remote computer by name.",
                ["computer": string(AgentToolArguments.maxNameBytes)], required: ["computer"]))
        }
        if claudeCodeEnabled {
            let folder = ["folder": string(AgentToolArguments.maxNameBytes)]
            tools.append(entry(AgentToolName.claudeCodeFolders,
                "List the folders Claude Code may work in on this Mac, and whether each is busy.", [:]))
            tools.append(entry(AgentToolName.claudeCodeSend,
                "Send a message to Claude Code in one folder. It starts and returns at once; the reply comes later.",
                ["folder": string(AgentToolArguments.maxNameBytes), "text": string(ClaudeCodeSurface.maxTextBytes),
                 "conversation": ["type": "string", "enum": ["continue", "new"]] as [String: Any]],
                required: ["folder", "text"]))
            tools.append(entry(AgentToolName.claudeCodeResult,
                "Read the status and reply of the last message sent to a folder.", folder, required: ["folder"]))
            tools.append(entry(AgentToolName.claudeCodeCancel,
                "Stop the message a folder is working on.", folder, required: ["folder"]))
        }
        return tools
    }
}

/// Executes validated agent tool calls against the plugin entry points. Errors are data:
/// `{"error": "Denied" | "Unsupported" | "Unavailable" | "Ambiguous" | "Unknown" | "Busy"}`.
@MainActor public final class AgentToolDispatcher {
    /// Marks windows the agent opened; they count toward the manager's 8-surface cap.
    public static let titlePrefix = "Shown by Babybear \u{2014} "
    public static let maxCandidates = 5

    private let surfaces: DisplaySurfaceManager
    private let launcher: () -> AppLaunching
    private let resolver: AppNameResolver
    private let opener: () -> ScreenSharingOpening
    private let computers: RemoteComputerStore
    private let claudeCode: ClaudeCodeSurface?
    private let isEnabled: (String) -> Bool
    private var opened: [SurfaceID] = []

    public init(surfaces: DisplaySurfaceManager, launcher: @escaping () -> AppLaunching,
                opener: @escaping () -> ScreenSharingOpening, computers: RemoteComputerStore = RemoteComputerStore(),
                resolver: AppNameResolver = AppNameResolver(), claudeCode: ClaudeCodeSurface? = nil,
                isEnabled: @escaping (String) -> Bool) {
        self.surfaces = surfaces; self.launcher = launcher; self.opener = opener
        self.computers = computers; self.resolver = resolver
        self.claudeCode = claudeCode; self.isEnabled = isEnabled
    }

    public var displayEnabled: Bool { isEnabled(DisplaySurfaceManager.pluginID) }
    public var appLauncherEnabled: Bool { isEnabled(AppLauncherCore.pluginID) }
    public var screenSharingEnabled: Bool { isEnabled(ScreenSharingCore.pluginID) }
    public var claudeCodeEnabled: Bool { claudeCode != nil && isEnabled(ClaudeCodeSurface.pluginID) }

    /// The catalog to register: only tools whose plugin is currently enabled.
    public func catalog() -> [[String: Any]] {
        AgentToolCatalog.entries(displayEnabled: displayEnabled, appLauncherEnabled: appLauncherEnabled,
                                 screenSharingEnabled: screenSharingEnabled, claudeCodeEnabled: claudeCodeEnabled)
    }

    public func perform(_ name: String, _ args: [String: Any]) async -> [String: Any] {
        do {
            switch name {
            case AgentToolName.displayShow:
                guard displayEnabled else { return ["error": "Unavailable"] }
                return try show(AgentToolArguments.show(args))
            case AgentToolName.displayClose:
                guard displayEnabled else { return ["error": "Unavailable"] }
                return close(try AgentToolArguments.close(args))
            case AgentToolName.displayList:
                guard displayEnabled else { return ["error": "Unavailable"] }
                try AgentToolArguments.empty(args)
                return ["surfaces": list()]
            case AgentToolName.appsLaunch:
                guard appLauncherEnabled else { return ["error": "Unavailable"] }
                return await launch(try AgentToolArguments.name(args, key: "name"))
            case AgentToolName.screenShareConnect:
                guard screenSharingEnabled else { return ["error": "Unavailable"] }
                return await connect(try AgentToolArguments.name(args, key: "computer"))
            case AgentToolName.claudeCodeFolders, AgentToolName.claudeCodeSend,
                 AgentToolName.claudeCodeResult, AgentToolName.claudeCodeCancel:
                guard claudeCodeEnabled, let claudeCode else { return ["error": "Unavailable"] }
                return try Self.claudeCode(claudeCode, name, args)
            default:
                return ["error": "Unsupported"]
            }
        } catch { return ["error": "Denied"] }
    }

    private static func claudeCode(_ surface: ClaudeCodeSurface, _ name: String, _ args: [String: Any]) throws -> [String: Any] {
        switch name {
        case AgentToolName.claudeCodeSend:
            let request = try AgentToolArguments.claudeCodeSend(args)
            return surface.send(folder: request.folder, text: request.text, startsNew: request.startsNew)
        case AgentToolName.claudeCodeResult: return surface.result(folder: try AgentToolArguments.name(args, key: "folder"))
        case AgentToolName.claudeCodeCancel: return surface.cancel(folder: try AgentToolArguments.name(args, key: "folder"))
        default: try AgentToolArguments.empty(args); return surface.list()
        }
    }

    // MARK: display

    private func prune() { let live = Set(surfaces.list().map(\.id)); opened.removeAll { !live.contains($0) } }

    private func show(_ request: AgentToolArguments.Show) throws -> [String: Any] {
        // Validate before replacing anything, so a bad URL never closes the old window.
        let url: URL
        switch surfaces.policy.validate(request.url) {
        case .failure: return ["error": "Denied"]
        case .success(let valid): url = valid
        }
        prune()
        if let replace = request.replaceID {
            guard let id = UUID(uuidString: replace), opened.contains(id) else { return ["error": "Denied"] }
            surfaces.close(id); opened.removeAll { $0 == id }
        }
        let content = DisplaySurfaceManager.content(for: url, kind: request.kind)
        let base = request.title.flatMap { $0.isEmpty ? nil : $0 } ?? DisplaySurfaceManager.title(nil, for: content)
        do {
            let id = try surfaces.open(content, title: Self.titlePrefix + base)
            prune(); opened.append(id)
            return ["id": id.uuidString, "kind": content.kindName, "url": url.absoluteString]
        } catch DisplaySurfaceError.pluginDisabled { return ["error": "Unavailable"] }
        catch { return ["error": "Denied"] }
    }

    private func close(_ id: String?) -> [String: Any] {
        prune()
        guard let id else {
            let targets = opened; opened.removeAll()
            for target in targets { surfaces.close(target) }
            return ["closed": targets.count]
        }
        // Only agent-opened surfaces can be closed by id.
        guard let uuid = UUID(uuidString: id), opened.contains(uuid) else { return ["error": "Denied"] }
        opened.removeAll { $0 == uuid }
        return ["closed": surfaces.close(uuid) ? 1 : 0]
    }

    private func list() -> [[String: Any]] {
        prune()
        let byID = Dictionary(uniqueKeysWithValues: surfaces.list().map { ($0.id, $0) })
        return opened.compactMap { byID[$0] }.map {
            ["id": $0.id.uuidString, "kind": $0.content.kindName, "title": $0.title, "url": $0.content.url.absoluteString]
        }
    }

    // MARK: apps and screen sharing

    private func launch(_ name: String) async -> [String: Any] {
        let launcher = launcher()
        let spoken = VoiceCommandPrefilter.words(name)
        switch resolver.resolve(spoken, in: launcher.installedApps(), lookup: { launcher.lookUpApp(bundleID: $0) }) {
        case .notFound: return ["error": "Unknown"]
        case .ambiguous(let apps):
            return ["error": "Ambiguous", "candidates": Array(apps.prefix(Self.maxCandidates).map(\.name))]
        case .app(let app):
            if launcher.isRunning(bundleID: app.bundleID), launcher.activate(bundleID: app.bundleID) {
                return ["launched": app.name, "activated": true]
            }
            return await launcher.launch(app) ? ["launched": app.name] : ["error": "Unavailable"]
        }
    }

    private func connect(_ name: String) async -> [String: Any] {
        let saved = computers.load()
        switch RemoteComputerMatcher().resolve(RemoteComputerMatcher.tokens(name), in: saved) {
        case .notFound: return ["error": "Unknown", "known": saved.map(\.name)]
        case .ambiguous(let found): return ["error": "Ambiguous", "candidates": found.map(\.name)]
        case .computer(let computer):
            guard let url = RemoteComputerHost.vncURL(computer.host) else { return ["error": "Denied"] }
            return await opener().open(url) ? ["connected_to": computer.name] : ["error": "Unavailable"]
        }
    }
}
