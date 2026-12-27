import Foundation

extension AgentToolArguments {
    static let kinds: Set<String> = ["image", "movie", "web"]

    struct Show: Equatable { let kind: String; let url: String; let title: String?; let replaceID: String? }

    static func show(_ args: [String: Any]) throws -> Show {
        let v = try strings(args, required: ["kind": 16, "url": maxURLBytes],
                            optional: ["title": maxTitleBytes, "replace_id": maxIDBytes])
        guard let kind = v["kind"], kinds.contains(kind), let url = v["url"] else { throw Failure.invalid }
        return Show(kind: kind, url: url, title: v["title"], replaceID: v["replace_id"])
    }

    static func close(_ args: [String: Any]) throws -> String? {
        guard Set(args.keys).isSubset(of: ["id"]) else { throw Failure.invalid }
        guard let raw = args["id"] else { return nil }
        guard let id = raw as? String, !(raw is NSNumber), !id.isEmpty, id.utf8.count <= maxIDBytes else { throw Failure.invalid }
        return id
    }
}

/// The `display.*` agent tools. They only close and list the windows they opened themselves.
@MainActor final class DisplayTools {
    nonisolated static let showTool = "display.show"
    nonisolated static let closeTool = "display.close"
    nonisolated static let listTool = "display.list"
    nonisolated static let toolNames = [showTool, closeTool, listTool]
    /// Marks windows the agent opened; they count toward the manager's 8-surface cap.
    static let titlePrefix = "Shown by Babybear \u{2014} "

    private let surfaces: DisplaySurfaceManager
    private var opened: [SurfaceID] = []

    init(surfaces: DisplaySurfaceManager) { self.surfaces = surfaces }

    var toolSet: PluginToolSet {
        PluginToolSet(pluginID: DisplaySurfaceManager.pluginID, tools: [
            PluginTool(
                name: Self.showTool,
                description: "Show an image, video or web page in a Softmax window. https URLs only (or http loopback).",
                properties: ["kind": ["type": "string", "enum": ["image", "movie", "web"]] as [String: Any],
                             "url": PluginTool.string(AgentToolArguments.maxURLBytes),
                             "title": PluginTool.string(AgentToolArguments.maxTitleBytes),
                             "replace_id": PluginTool.string(AgentToolArguments.maxIDBytes)],
                required: ["kind", "url"],
                perform: { try self.show(AgentToolArguments.show($0)) }),
            PluginTool(
                name: Self.closeTool,
                description: "Close one window opened by display_show, or all of them when id is omitted.",
                properties: ["id": PluginTool.string(AgentToolArguments.maxIDBytes)],
                perform: { self.close(try AgentToolArguments.close($0)) }),
            PluginTool(
                name: Self.listTool,
                description: "List windows opened by display_show.",
                perform: {
                    try AgentToolArguments.empty($0)
                    return ["surfaces": self.list()]
                })
        ])
    }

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
}
