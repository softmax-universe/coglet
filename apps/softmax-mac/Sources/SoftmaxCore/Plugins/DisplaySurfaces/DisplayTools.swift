import Foundation

extension AgentToolArguments {
    static let kinds: Set<String> = ["image", "movie", "web", "text", "table"]

    struct Show: Equatable {
        let kind: String; let url: String?; let text: String?; let title: String?; let replaceID: String?
        var collection: DisplayImageCollection? = nil
    }

    static func show(_ args: [String: Any]) throws -> Show {
        guard let kind = args["kind"] as? String, kinds.contains(kind) else { throw Failure.invalid }
        if let collection = try imageCollection(args) {
            let rest = args.filter { $0.key != "images" && $0.key != "info" }
            let v = try strings(rest, required: ["kind": 16], optional: ["title": maxTitleBytes, "replace_id": maxIDBytes])
            return Show(kind: kind, url: nil, text: nil, title: v["title"], replaceID: v["replace_id"], collection: collection)
        }
        let inline = kind == "text" || kind == "table"
        let field = inline ? "text" : "url"
        let v = try strings(args, required: ["kind": 16, field: inline ? DisplayTextPolicy.maxBytes : maxURLBytes],
                            optional: ["title": maxTitleBytes, "replace_id": maxIDBytes])
        return Show(kind: kind, url: v["url"], text: v["text"], title: v["title"], replaceID: v["replace_id"])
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
<<<<<<< 7ccfd6d1648f23eb2e8ad63d064be7d564cfe8ab
    nonisolated static let toolNames = [showTool, closeTool, listTool, "display.stage_files", "display.pin_widget", "display.update_widget"] + sceneToolNames + mapToolNames + audioToolNames + pdfToolNames + annotationToolNames + sourceToolNames + whiteboardToolNames + liveToolNames + presentationToolNames
=======
    nonisolated static let toolNames = [showTool, closeTool, listTool, "display.stage_files", "display.pin_widget", "display.update_widget"] + sceneToolNames + mapToolNames + audioToolNames + annotationToolNames + sourceToolNames + whiteboardToolNames + liveToolNames + presentationToolNames + imageToolNames
>>>>>>> 54d4f3ec8dbd7312ee24f0819e0c3ea76f6e4b73
    /// Marks windows the agent opened; they count toward the manager's 8-surface cap.
    static let titlePrefix = "Shown by Babybear \u{2014} "

    let surfaces: DisplaySurfaceManager
    var opened: [SurfaceID] = []

    init(surfaces: DisplaySurfaceManager) { self.surfaces = surfaces }

    var toolSet: PluginToolSet {
        PluginToolSet(pluginID: DisplaySurfaceManager.pluginID, tools: [
            PluginTool(
                name: Self.showTool,
                description: "Show data in a Softmax window: use text for a long answer or plan, table for comparisons or results (TSV with header, 2-200 rows including header, 1-20 columns). Supply text, at most 8192 UTF-8 bytes; literal, no links followed. For image/movie/web supply url (https or http loopback). For an image gallery, supply images instead of url: 1-32 objects with url and optional title/caption/source (2048 UTF-8 bytes each); optional info boolean shows metadata. Arrow keys browse, C compares adjacent images, I toggles metadata, +/- zoom, 0 fits. Optional title and replace_id.",
                properties: ["kind": ["type": "string", "enum": ["image", "movie", "web", "text", "table"]] as [String: Any],
                             "images": AgentToolArguments.imageProperties,
                             "info": ["type": "boolean"],
                             "url": PluginTool.string(AgentToolArguments.maxURLBytes),
                             "text": PluginTool.string(DisplayTextPolicy.maxBytes),
                             "title": PluginTool.string(AgentToolArguments.maxTitleBytes),
                             "replace_id": PluginTool.string(AgentToolArguments.maxIDBytes)],
                required: ["kind"],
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
<<<<<<< 7ccfd6d1648f23eb2e8ad63d064be7d564cfe8ab
        ] + workspaceTools + sceneTools + mapTools + audioTools + pdfTools + annotationTools + sourceTools + whiteboardTools + liveTools + presentationTools)
=======
        ] + workspaceTools + sceneTools + mapTools + audioTools + annotationTools + sourceTools + whiteboardTools + liveTools + presentationTools + imageTools)
>>>>>>> 54d4f3ec8dbd7312ee24f0819e0c3ea76f6e4b73
    }

    func prune() { let live = Set(surfaces.list().map(\.id)); opened.removeAll { !live.contains($0) } }

    private func show(_ request: AgentToolArguments.Show) throws -> [String: Any] {
        // All admission checks precede replacement (including plugin enablement and TSV bounds).
        let content: DisplayContent
        if let collection = request.collection {
            content = .imageCollection(collection)
        } else if let text = request.text {
            content = request.kind == "table" ? .table(text) : .text(text)
        } else if let raw = request.url, case .success(let url) = surfaces.policy.validate(raw) {
            content = DisplaySurfaceManager.content(for: url, kind: request.kind)
        } else { return ["error": "Denied"] }
        do { try surfaces.validate(content) }
        catch DisplaySurfaceError.pluginDisabled { return ["error": "Unavailable"] }
        catch { return ["error": "Denied"] }
        prune()
        if let replace = request.replaceID {
            guard let id = UUID(uuidString: replace), opened.contains(id) else { return ["error": "Denied"] }
            surfaces.close(id); opened.removeAll { $0 == id }
        }
        let base = request.title.flatMap { $0.isEmpty ? nil : $0 } ?? DisplaySurfaceManager.title(nil, for: content)
        do {
            let id = try surfaces.open(content, title: Self.titlePrefix + base)
            prune(); opened.append(id)
            var result: [String: Any] = ["id": id.uuidString, "kind": content.kindName]
            if let url = content.url { result["url"] = url.absoluteString }
            return result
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
            var row: [String: Any] = ["id": $0.id.uuidString, "kind": $0.content.kindName, "title": $0.title]
            if let url = $0.content.url { row["url"] = url.absoluteString }
            if let state = surfaces.windows[$0.id]?.pdfState() { row["state"] = state.dictionary }
            return row
        }
    }
}
