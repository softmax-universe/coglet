import Foundation

/// Global screen points with the origin at the primary display's top-left and y increasing downward:
/// the space of the `screen.active_window` bounds. `targetFrame` is a snapshot of a window's bounds that
/// marks are relative to; the window is neither tracked nor read.
public struct ScreenAnnotations: Codable, Equatable, Sendable {
    public static let defaultLifetime = 10.0
    public struct Frame: Codable, Equatable, Sendable {
        public let x: Double
        public let y: Double
        public let width: Double
        public let height: Double
        public init(x: Double, y: Double, width: Double, height: Double) {
            self.x = x; self.y = y; self.width = width; self.height = height
        }
        var valid: Bool {
            [x, y, width, height].allSatisfy { $0.isFinite && abs($0) <= 100_000 } && width > 0 && height > 0
        }
    }
    public struct Mark: Codable, Equatable, Sendable {
        public enum Kind: String, Codable, Sendable, CaseIterable { case highlight, circle, arrow, callout, pointer }
        /// The corner of `frame` an arrow starts at; it points at the opposite corner.
        public enum Corner: String, Codable, Sendable, CaseIterable {
            case topLeft = "top_left", topRight = "top_right", bottomLeft = "bottom_left", bottomRight = "bottom_right"
        }
        public let kind: Kind
        public let frame: Frame
        public let label: String?
        public let tail: Corner?
        public init(kind: Kind, frame: Frame, label: String? = nil, tail: Corner? = nil) {
            self.kind = kind; self.frame = frame; self.label = label; self.tail = tail
        }
    }
    public let marks: [Mark]
    public let ttl: Double?
    public let targetFrame: Frame?
    public var lifetime: Double { ttl ?? Self.defaultLifetime }
    public init(marks: [Mark], ttl: Double? = nil, targetFrame: Frame? = nil) {
        self.marks = marks; self.ttl = ttl; self.targetFrame = targetFrame
    }
    public func validate() throws {
        guard (1...32).contains(marks.count), lifetime.isFinite, (1...60).contains(lifetime),
              targetFrame.map(\.valid) ?? true,
              marks.allSatisfy({ mark in
                  mark.frame.valid && (mark.label.map { !$0.isEmpty && $0.utf8.count <= 80 } ?? true)
              }) else { throw AgentToolArguments.Failure.invalid }
    }
}

@MainActor public protocol ScreenAnnotationHosting: AnyObject {
    /// Replaces every mark and returns how many are on a display. The host owns expiry and dismissal.
    func show(_ annotations: ScreenAnnotations) -> Int
    func clear()
}

extension DisplayTools {
    nonisolated static let annotationToolNames = ["display.annotate_screen", "display.clear_annotations"]
    var annotationTools: [PluginTool] {
        let number: [String: Any] = ["type": "number"]
        let frame: [String: Any] = ["type": "object", "additionalProperties": false,
            "properties": ["x": number, "y": number, "width": number, "height": number],
            "required": ["x", "y", "width", "height"]]
        let mark: [String: Any] = ["type": "object", "additionalProperties": false, "required": ["kind", "frame"],
            "properties": [
                "kind": ["type": "string", "enum": ScreenAnnotations.Mark.Kind.allCases.map(\.rawValue)] as [String: Any],
                "tail": ["type": "string", "enum": ScreenAnnotations.Mark.Corner.allCases.map(\.rawValue)] as [String: Any],
                "frame": frame, "label": PluginTool.string(80)]]
        // The planner clips descriptions at 512 characters.
        return [PluginTool(name: Self.annotationToolNames[0],
            description: "Point at things on the Mac's screen with temporary click-through marks, replacing earlier ones. Frames are screen points, top-left origin, y down, like screen.active_window bounds. targetFrame (a window's bounds) makes mark frames relative to it. callout marks are numbered in order. An arrow runs from the tail corner of its frame (default bottom_left) to the opposite one. ttl seconds, default 10, 1-60.",
            properties: ["marks": ["type": "array", "minItems": 1, "maxItems": 32, "items": mark] as [String: Any],
                "ttl": ["type": "number", "minimum": 1, "maximum": 60] as [String: Any], "targetFrame": frame],
            required: ["marks"], perform: { args in
                guard Set(args.keys).isSubset(of: ["marks", "ttl", "targetFrame"]),
                      JSONSerialization.isValidJSONObject(args) else { throw AgentToolArguments.Failure.invalid }
                func closedFrame(_ raw: Any?) -> Bool {
                    guard let frame = raw as? [String: Any] else { return false }
                    return Set(frame.keys) == ["x", "y", "width", "height"]
                }
                guard let marks = args["marks"] as? [[String: Any]], marks.allSatisfy({ mark in
                    Set(mark.keys).isSubset(of: ["kind", "frame", "label", "tail"]) && closedFrame(mark["frame"])
                        && (mark["label"] == nil || mark["label"] is String)
                        && (mark["tail"] == nil || mark["tail"] is String)
                }), args["targetFrame"] == nil || closedFrame(args["targetFrame"]),
                    !(args["ttl"] is NSNull) else { throw AgentToolArguments.Failure.invalid }
                let data = try JSONSerialization.data(withJSONObject: args)
                guard data.count <= 32_768 else { throw AgentToolArguments.Failure.invalid }
                let batch = try JSONDecoder().decode(ScreenAnnotations.self, from: data)
                try batch.validate()
                guard self.surfaces.isEnabled, let host = self.surfaces.annotationHost else { return ["error": "Unavailable"] }
                let shown = host.show(batch)
                guard shown > 0 else { return ["error": "Denied", "note": "No mark is on a display."] }
                return ["shown": shown, "ttl": batch.lifetime]
            }),
            PluginTool(name: Self.annotationToolNames[1], description: "Remove every screen annotation now.",
                perform: { args in
                    try AgentToolArguments.empty(args)
                    self.surfaces.annotationHost?.clear()
                    return ["cleared": true]
                })]
    }
}
