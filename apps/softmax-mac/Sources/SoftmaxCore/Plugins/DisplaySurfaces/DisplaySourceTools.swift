import Foundation
import CoreFoundation

extension DisplayTools {
    nonisolated static let sourceToolNames = ["display.show_code", "display.show_diff", "display.append_log", "display.diff_decisions"]
    var sourceTools: [PluginTool] {
        [PluginTool(name: Self.sourceToolNames[0],
            description: "Show read-only code with line numbers, syntax highlighting and jump-to-line. text <=8192 UTF-8 bytes; language defaults to plain, line to 1. Never executes code or reads paths.",
            properties: ["text": PluginTool.string(8192), "title": PluginTool.string(256),
                         "language": ["type": "string", "enum": DisplaySourcePolicy.languages],
                         "line": ["type": "integer", "minimum": 1, "maximum": 8193]], required: ["text"],
            perform: { args in
                let v = try AgentToolArguments.strings(args.filter { $0.key != "line" }, required: ["text": 8192],
                                                       optional: ["title": 256, "language": 16])
                let line = try Self.sourceLine(args["line"])
                return try self.openSource(.code(DisplayCode(text: v["text"]!, language: v["language"] ?? "plain", line: line)), title: v["title"])
            }),
         PluginTool(name: Self.sourceToolNames[1],
            description: "Show a supplied unified diff (text <=8192 UTF-8 bytes, up to 100 @@ hunks). layout unified or side_by_side. review true offers per-hunk Approve/Reject; poll display.diff_decisions for user choices. No patch is applied.",
            properties: ["text": PluginTool.string(8192), "title": PluginTool.string(256),
                         "layout": ["type": "string", "enum": ["unified", "side_by_side"]], "review": ["type": "boolean"]], required: ["text"],
            perform: { args in
                let v = try AgentToolArguments.strings(args.filter { $0.key != "review" }, required: ["text": 8192],
                                                       optional: ["title": 256, "layout": 16])
                guard v["layout"] == nil || ["unified", "side_by_side"].contains(v["layout"]!) else { throw AgentToolArguments.Failure.invalid }
                var review = false
                if let raw = args["review"] {
                    guard let value = raw as? NSNumber, CFGetTypeID(value) == CFBooleanGetTypeID() else { throw AgentToolArguments.Failure.invalid }
                    review = value.boolValue
                }
                return try self.openSource(.diff(DisplayDiff(text: v["text"]!, sideBySide: v["layout"] == "side_by_side", review: review)), title: v["title"])
            }),
         PluginTool(name: Self.sourceToolNames[2],
            description: "Append literal ANSI/plain output to an agent-owned log window, or create one by omitting id. text <=8192 UTF-8 bytes per call. Retains newest 64 KiB/2000 lines, SGR foreground only; never executes commands. Copy/export saves the visible plain tail.",
            properties: ["text": PluginTool.string(8192), "id": PluginTool.string(128), "title": PluginTool.string(256)], required: ["text"],
            perform: { args in
                let v = try AgentToolArguments.strings(args, required: [:], optional: ["text": 8192, "id": 128, "title": 256])
                guard v["text"] != nil else { throw AgentToolArguments.Failure.invalid }
                self.prune()
                guard self.surfaces.isEnabled else { return ["error": "Unavailable"] }
                if let raw = v["id"] {
                    guard v["title"] == nil, let id = UUID(uuidString: raw), self.opened.contains(id),
                          try self.surfaces.appendLog(id, text: v["text"]!) else { return ["error": "Denied"] }
                    return ["id": id.uuidString, "kind": "log"]
                }
                var log = DisplayLog(); try log.append(v["text"]!)
                return try self.openSource(.log(log), title: v["title"])
            }),
         PluginTool(name: Self.sourceToolNames[3],
            description: "Read per-hunk user review decisions for an agent-opened diff. Hunk indices are zero-based, approved is a boolean. Unanswered hunks are absent; decisions do not apply a patch.",
            properties: ["id": PluginTool.string(128)], required: ["id"],
            perform: { args in
                let v = try AgentToolArguments.strings(args, required: ["id": 128])
                self.prune()
                guard self.surfaces.isEnabled else { return ["error": "Unavailable"] }
                guard let id = UUID(uuidString: v["id"]!), self.opened.contains(id),
                      let decisions = self.surfaces.diffDecisions(id) else { return ["error": "Denied"] }
                return ["id": id.uuidString, "decisions": decisions.keys.sorted().map { ["hunk": $0, "approved": decisions[$0]!] as [String: Any] }]
            })]
    }

    private func openSource(_ content: DisplayContent, title: String?) throws -> [String: Any] {
        let base = title.flatMap { $0.isEmpty ? nil : $0 } ?? DisplaySurfaceManager.title(nil, for: content)
        let id = try surfaces.open(content, title: Self.titlePrefix + base)
        prune(); opened.append(id)
        return ["id": id.uuidString, "kind": content.kindName]
    }

    private static func sourceLine(_ raw: Any?) throws -> Int {
        guard let raw else { return 1 }
        guard let number = raw as? NSNumber, CFGetTypeID(number) != CFBooleanGetTypeID(),
              number.doubleValue.isFinite, number.doubleValue.rounded() == number.doubleValue,
              (1...8193).contains(number.doubleValue) else { throw AgentToolArguments.Failure.invalid }
        return number.intValue
    }
}
