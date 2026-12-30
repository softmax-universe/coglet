import Foundation
import CoreFoundation

/// Non-destructive recipe. Coordinates use the original image, normalized from the top left.
/// Exports flatten only the visible crop and annotations; the original is never overwritten.
public struct DisplayImageEdit: Codable, Equatable, Sendable {
    public struct Rect: Codable, Equatable, Sendable {
        public var x: Double
        public var y: Double
        public var width: Double
        public var height: Double
        public init(x: Double, y: Double, width: Double, height: Double) {
            self.x = x; self.y = y; self.width = width; self.height = height
        }
        public static let full = Rect(x: 0, y: 0, width: 1, height: 1)
        var valid: Bool {
            [x, y, width, height].allSatisfy(\.isFinite) && x >= 0 && y >= 0 && width > 0 && height > 0
                && x + width <= 1.00000001 && y + height <= 1.00000001
        }
    }
    public struct Annotation: Codable, Equatable, Sendable {
        public enum Kind: String, Codable, CaseIterable, Sendable { case arrow, box, text, blur, pixelate }
        public var kind: Kind
        public var rect: Rect
        public var text: String?
        public init(kind: Kind, rect: Rect, text: String? = nil) {
            self.kind = kind; self.rect = rect; self.text = text
        }
    }
    public var crop: Rect
    public var outputWidth: Int?
    public var annotations: [Annotation]
    public init(crop: Rect = .full, outputWidth: Int? = nil, annotations: [Annotation] = []) {
        self.crop = crop; self.outputWidth = outputWidth; self.annotations = annotations
    }
    public func validate() throws {
        guard crop.valid, outputWidth.map({ (1...4096).contains($0) }) ?? true,
              annotations.count <= 100, annotations.allSatisfy({ item in
                  item.rect.valid && (item.text?.utf8.count ?? 0) <= 512
                      && (item.kind != .text || !(item.text ?? "").isEmpty)
              }) else { throw DisplaySurfaceError.invalidImageEdit }
    }
}

extension DisplayTools {
    nonisolated static let imageToolNames = ["display.edit_image", "display.annotate_image"]
    var imageTools: [PluginTool] {
        Self.imageToolNames.map { name in
            let updating = name == "display.annotate_image"
            return PluginTool(name: name,
                description: "Open an image editor with url and optional recipe, or replace the complete recipe of an agent-owned editor using id. Recipe: crop {x,y,width,height} normalized from original top-left (default full), outputWidth 1-4096 (optional), annotations array (max 100): {kind: arrow|box|text|blur|pixelate, rect: {x,y,width,height}, text: optional callout}. Arrow runs top-left to bottom-right. Edits remain reversible in app; user exports flattened PNG. Blur/pixelation are visual obscuring, not guaranteed secret removal. No automatic file writes.",
                properties: updating ? ["id": PluginTool.string(AgentToolArguments.maxIDBytes), "recipe": Self.recipeSchema]
                    : ["url": PluginTool.string(AgentToolArguments.maxURLBytes), "title": PluginTool.string(AgentToolArguments.maxTitleBytes), "recipe": Self.recipeSchema],
                required: updating ? ["id", "recipe"] : ["url"],
                perform: { try self.editImage($0, updating: updating) })
        }
    }
    private static var recipeSchema: [String: Any] {
        let number: [String: Any] = ["type": "number", "minimum": 0, "maximum": 1]
        let rect: [String: Any] = ["type": "object", "additionalProperties": false,
            "properties": ["x": number, "y": number, "width": number, "height": number],
            "required": ["x", "y", "width", "height"]]
        return ["type": "object", "additionalProperties": false, "properties": [
            "crop": rect, "outputWidth": ["type": "integer", "minimum": 1, "maximum": 4096],
            "annotations": ["type": "array", "maxItems": 100, "items": ["type": "object",
                "additionalProperties": false, "required": ["kind", "rect"], "properties": [
                    "kind": ["type": "string", "enum": DisplayImageEdit.Annotation.Kind.allCases.map(\.rawValue)],
                    "rect": rect, "text": PluginTool.string(512)]]]]]
    }
    private func editImage(_ args: [String: Any], updating: Bool) throws -> [String: Any] {
        guard Set(args.keys).isSubset(of: updating ? ["id", "recipe"] : ["url", "title", "recipe"]) else {
            throw AgentToolArguments.Failure.invalid
        }
        var recipe = DisplayImageEdit()
        if let raw = args["recipe"] {
            guard let object = raw as? [String: Any], JSONSerialization.isValidJSONObject(object),
                  Set(object.keys).isSubset(of: ["crop", "outputWidth", "annotations"]) else {
                throw AgentToolArguments.Failure.invalid
            }
            func validRect(_ raw: Any) -> Bool {
                guard let rect = raw as? [String: Any] else { return false }
                return Set(rect.keys) == Set(["x", "y", "width", "height"])
                    && rect.values.allSatisfy { value in
                        guard let n = value as? NSNumber else { return false }
                        return CFGetTypeID(n) != CFBooleanGetTypeID()
                    }
            }
            if let crop = object["crop"], !validRect(crop) { throw AgentToolArguments.Failure.invalid }
            if let annotations = object["annotations"] {
                guard let items = annotations as? [[String: Any]], items.count <= 100,
                      items.allSatisfy({ item in
                          Set(item.keys).isSubset(of: ["kind", "rect", "text"])
                              && item["rect"].map(validRect) == true
                      }) else { throw AgentToolArguments.Failure.invalid }
            }
            let data = try JSONSerialization.data(withJSONObject: object)
            guard data.count <= 128 * 1024 else { throw AgentToolArguments.Failure.invalid }
            // Apply defaults explicitly; JSONDecoder still validates types and finite numbers.
            var defaults: [String: Any] = ["crop": ["x": 0, "y": 0, "width": 1, "height": 1], "annotations": []]
            defaults.merge(object) { _, new in new }
            recipe = try JSONDecoder().decode(DisplayImageEdit.self, from: JSONSerialization.data(withJSONObject: defaults))
        } else if updating { throw AgentToolArguments.Failure.invalid }
        try recipe.validate()
        guard surfaces.isEnabled else { return ["error": "Unavailable"] }
        prune()
        if updating {
            guard let raw = args["id"] as? String, let id = UUID(uuidString: raw), opened.contains(id),
                  try surfaces.updateImageEdit(id, recipe: recipe) else { return ["error": "Denied"] }
            return ["id": id.uuidString, "kind": "image-editor"]
        }
        let strings = try AgentToolArguments.strings(args.filter { $0.key != "recipe" },
            required: ["url": AgentToolArguments.maxURLBytes], optional: ["title": AgentToolArguments.maxTitleBytes])
        guard let raw = strings["url"], case .success(let url) = surfaces.policy.validate(raw) else { return ["error": "Denied"] }
        let id = try surfaces.open(.imageEditor(url, recipe), title: Self.titlePrefix + (strings["title"] ?? "Image editor"))
        prune(); opened.append(id)
        return ["id": id.uuidString, "kind": "image-editor"]
    }
}
