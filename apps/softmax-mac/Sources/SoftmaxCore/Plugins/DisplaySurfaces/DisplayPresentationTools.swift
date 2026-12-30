import Foundation

extension DisplayTools {
    nonisolated static let presentationToolNames = ["display.kinds", "display.present", "display.update_presentation"]

    /// Companion apps use the existing authenticated domains.sock tool route; no new ingress.
    var presentationTools: [PluginTool] {
        [PluginTool(name: "display.kinds", description: "List enabled native presentation kinds and their closed payload schemas.", perform: { args in
            try AgentToolArguments.empty(args)
            return ["kinds": self.surfaces.surfaceRegistry.kinds.map { kind -> [String: Any] in
                if let definition = try? self.surfaces.surfaceRegistry.definition(for: kind) {
                    return ["kind": kind, "description": definition.summary, "parameters": definition.toolSchema]
                }
                return ["kind": kind, "tool": "display.show or the kind's built-in display tool"]
            }]
        }), PluginTool(name: "display.present", description: "Open a locally registered native presentation. Use display.kinds for its schema. URLs pass the shared display policy; text is bounded opaque data, never installed executable code.",
            properties: Self.presentationProperties, required: ["kind"], perform: { args in
                let value = try Self.presentation(args, updating: false)
                let title = args["title"] as? String
                let id = try self.surfaces.open(.presentation(value), title: Self.titlePrefix + (title ?? value.kind))
                self.prune(); self.opened.append(id)
                return ["id": id.uuidString, "kind": value.kind]
            }), PluginTool(name: "display.update_presentation", description: "Update only a presentation opened by display.present, without changing its kind.",
                properties: Self.presentationProperties.merging(["id": PluginTool.string(AgentToolArguments.maxIDBytes)]) { _, new in new },
                required: ["id", "kind"], perform: { args in
                    let value = try Self.presentation(args, updating: true)
                    self.prune()
                    guard let raw = args["id"] as? String, let id = UUID(uuidString: raw), self.opened.contains(id) else {
                        return ["error": "Denied"]
                    }
                    return ["updated": try self.surfaces.updatePresentation(id, presentation: value)]
                })]
    }

    private static var presentationProperties: [String: Any] {
        ["kind": PluginTool.string(64), "text": PluginTool.string(DisplayTextPolicy.maxBytes),
         "url": PluginTool.string(DisplayURLPolicy.maxURLBytes), "title": PluginTool.string(AgentToolArguments.maxTitleBytes)]
    }

    private static func presentation(_ args: [String: Any], updating: Bool) throws -> DisplayPresentation {
        var optional = ["text": DisplayTextPolicy.maxBytes, "url": DisplayURLPolicy.maxURLBytes,
                        "title": AgentToolArguments.maxTitleBytes]
        if updating { optional["id"] = AgentToolArguments.maxIDBytes }
        let values = try AgentToolArguments.strings(args, required: ["kind": 64], optional: optional)
        var url: URL?
        if let raw = values["url"] {
            guard let parsed = URL(string: raw) else { throw AgentToolArguments.Failure.invalid }
            url = parsed
        }
        return DisplayPresentation(kind: values["kind"]!, text: values["text"] ?? "", url: url)
    }
}
