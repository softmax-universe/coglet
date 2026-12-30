import Foundation
import CoreFoundation

extension DisplayTools {
    var workspaceTools: [PluginTool] {
        let fields: [String: Any] = [
            "title": PluginTool.string(160), "detail": PluginTool.string(2048),
            "progress": ["type": "number", "minimum": 0, "maximum": 1],
            "deadline": ["type": "number", "minimum": 0, "maximum": 253402300799],
            "metrics": ["type": "array", "maxItems": 8, "items": [
                "type": "object", "properties": ["key": PluginTool.string(80), "value": PluginTool.string(160)],
                "required": ["key", "value"], "additionalProperties": false] as [String: Any]]
        ]
        var updateFields = fields
        updateFields["id"] = PluginTool.string(AgentToolArguments.maxIDBytes)
        return [
            PluginTool(name: "display.stage_files",
                       description: "Show 1-32 local file URLs in a floating shelf with preview, Finder reveal and drag-out. Only the surfaces folder or user-chosen paths are allowed. Does not copy or move files.",
                       properties: ["urls": ["type": "array", "minItems": 1, "maxItems": 32,
                                             "items": PluginTool.string(DisplayURLPolicy.maxURLBytes)]], required: ["urls"]) { args in
                guard Set(args.keys) == ["urls"], let raw = args["urls"] as? [String], (1...32).contains(raw.count)
                else { throw AgentToolArguments.Failure.invalid }
                let urls = try raw.map { value -> URL in
                    guard case .success(let url) = self.surfaces.policy.validate(value), url.isFileURL
                    else { throw AgentToolArguments.Failure.invalid }
                    return url
                }
                return try self.openWorkspace(.shelf(urls))
            },
            PluginTool(name: "display.pin_widget",
                       description: "Pin a live card at the screen edge. Literal title/detail, optional progress 0-1, deadline as Unix seconds, and up to 8 key/value metrics. Use update_widget to replace its data in place.",
                       properties: fields, required: ["title"]) { args in
                try self.openWorkspace(.widget(Self.widget(args, updating: false)))
            },
            PluginTool(name: "display.update_widget",
                       description: "Replace an agent-opened pinned card's data in place, without focus changes. Supply id and title; omitted optional fields are cleared. Cannot update other windows.",
                       properties: updateFields, required: ["id", "title"]) { args in
                let widget = try Self.widget(args, updating: true)
                self.prune()
                guard let raw = args["id"] as? String, let id = UUID(uuidString: raw), self.opened.contains(id)
                else { return ["error": "Denied"] }
                guard self.surfaces.isEnabled else { return ["error": "Unavailable"] }
                return try self.surfaces.updateWidget(id, widget: widget) ? ["id": id.uuidString] : ["error": "Denied"]
            }
        ]
    }

    private func openWorkspace(_ content: DisplayContent) throws -> [String: Any] {
        guard surfaces.isEnabled else { return ["error": "Unavailable"] }
        let id = try surfaces.open(content, title: Self.titlePrefix + DisplaySurfaceManager.title(nil, for: content))
        prune(); opened.append(id)
        return ["id": id.uuidString, "kind": content.kindName]
    }

    private static func widget(_ args: [String: Any], updating: Bool) throws -> DisplayWidget {
        let keys: Set<String> = ["title", "detail", "progress", "deadline", "metrics"]
        guard Set(args.keys).isSubset(of: updating ? keys.union(["id"]) : keys),
              let title = args["title"] as? String,
              args["detail"] == nil || args["detail"] is String else { throw AgentToolArguments.Failure.invalid }
        func number(_ key: String) throws -> Double? {
            guard let raw = args[key] else { return nil }
            guard !(raw is String), let n = raw as? NSNumber, CFGetTypeID(n) != CFBooleanGetTypeID(), n.doubleValue.isFinite
            else { throw AgentToolArguments.Failure.invalid }
            return n.doubleValue
        }
        var metrics: [DisplayWidget.Metric] = []
        if let raw = args["metrics"] {
            guard let rows = raw as? [[String: Any]], rows.count <= 8 else { throw AgentToolArguments.Failure.invalid }
            for row in rows {
                guard Set(row.keys) == ["key", "value"], let key = row["key"] as? String,
                      let value = row["value"] as? String else { throw AgentToolArguments.Failure.invalid }
                metrics.append(.init(key: key, value: value))
            }
        }
        let result = DisplayWidget(title: title, detail: args["detail"] as? String ?? "",
                                   progress: try number("progress"),
                                   deadline: try number("deadline").map { Date(timeIntervalSince1970: $0) }, metrics: metrics)
        try result.validate()
        return result
    }
}
