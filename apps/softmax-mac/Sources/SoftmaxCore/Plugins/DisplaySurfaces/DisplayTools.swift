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
        ] + workspaceTools + sceneTools + mapTools + audioTools + pdfTools + annotationTools + sourceTools + whiteboardTools + liveTools + presentationTools + imageTools + uiTools)
