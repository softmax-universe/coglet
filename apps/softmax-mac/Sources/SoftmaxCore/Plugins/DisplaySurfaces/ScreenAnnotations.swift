import Foundation

/// AppKit global screen points: origin at the primary display's bottom-left, y increasing upward.
/// A supplied targetFrame is a snapshot, not a tracked window or a request for window access.
public struct ScreenAnnotations: Codable, Equatable, Sendable {
    public struct Frame: Codable, Equatable, Sendable {
        public let x: Double
        public let y: Double
        public let width: Double
        public let height: Double
        public init(x: Double, y: Double, width: Double, height: Double) {
            self.x = x; self.y = y; self.width = width; self.height = height
        }
        var valid: Bool {
            [x, y, width, height].allSatisfy { $0.isFinite && abs($0) <= 100_000 }
                && width > 0 && height > 0
        }
    }
    public struct Mark: Codable, Equatable, Sendable {
        public enum Kind: String, Codable, Sendable { case highlight, circle, arrow, callout, pointer }
        public let kind: Kind
        public let frame: Frame
        public let label: String?
        public init(kind: Kind, frame: Frame, label: String? = nil) {
            self.kind = kind; self.frame = frame; self.label = label
        }
    }
    public let marks: [Mark]
    public let ttl: Double?
    public let targetFrame: Frame?
    public var lifetime: Double { ttl ?? 10 }
    public init(marks: [Mark], ttl: Double? = nil, targetFrame: Frame? = nil) {
        self.marks = marks; self.ttl = ttl; self.targetFrame = targetFrame
    }
    public func validate() throws {
        guard (1...32).contains(marks.count), lifetime.isFinite, (0.1...60).contains(lifetime),
              targetFrame.map(\.valid) ?? true,
              marks.allSatisfy({ mark in
                  mark.frame.valid && (mark.label.map { !$0.isEmpty && $0.utf8.count <= 80 } ?? true)
              }) else { throw AgentToolArguments.Failure.invalid }
    }
}

@MainActor public protocol ScreenAnnotationHosting: AnyObject {
    /// Replaces the entire batch; implementation owns expiry and user dismissal.
    func show(_ annotations: ScreenAnnotations)
    func clear()
}

extension DisplayTools {
    nonisolated static let annotationToolNames = ["display.annotate_screen", "display.clear_annotations"]
    var annotationTools: [PluginTool] {
        let number: [String: Any] = ["type": "number"]
        let frame: [String: Any] = ["type": "object", "additionalProperties": false,
            "properties": ["x": number, "y": number, "width": number, "height": number],
            "required": ["x", "y", "width", "height"]]
        return [PluginTool(name: Self.annotationToolNames[0],
            description: "Replace temporary click-through screen annotations. AppKit global screen points, bottom-left origin, y upward (not screenshot pixels). Optional targetFrame translates marks relative to a caller-supplied window-frame snapshot; no tracking. Up to 32 marks: highlight, circle, arrow (bottom-left to top-right of frame), callout (auto numbered), pointer (pulsing ring). Positive frame sizes; optional label up to 80 UTF-8 bytes. ttl defaults to 10 seconds, range 0.1-60. Escape where available or Dismiss Overlay in the status menu clears all marks.",
            properties: ["marks": ["type": "array", "minItems": 1, "maxItems": 32,
                "items": ["type": "object", "additionalProperties": false,
                    "properties": ["kind": ["type": "string", "enum": ["highlight", "circle", "arrow", "callout", "pointer"]],
                        "frame": frame, "label": PluginTool.string(80)], "required": ["kind", "frame"]]],
                "ttl": ["type": "number", "minimum": 0.1, "maximum": 60], "targetFrame": frame],
            required: ["marks"], perform: { args in
                guard Set(args.keys).isSubset(of: ["marks", "ttl", "targetFrame"]),
                      JSONSerialization.isValidJSONObject(args) else { throw AgentToolArguments.Failure.invalid }
                let data = try JSONSerialization.data(withJSONObject: args)
                guard data.count <= 32_768 else { throw AgentToolArguments.Failure.invalid }
                let batch = try JSONDecoder().decode(ScreenAnnotations.self, from: data)
                try batch.validate()
                guard self.surfaces.isEnabled, let host = self.surfaces.annotationHost else { return ["error": "Unavailable"] }
                host.show(batch)
                return ["shown": batch.marks.count, "ttl": batch.lifetime]
            }), PluginTool(name: Self.annotationToolNames[1], description: "Immediately clear all screen annotations.", perform: { args in
                try AgentToolArguments.empty(args)
                self.surfaces.annotationHost?.clear()
                return ["cleared": true]
            })]
    }
}
