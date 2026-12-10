import Foundation

// MARK: - Document (validated marks + id counters)

public struct OverlaySketchDocument: Equatable, Sendable {
    public internal(set) var marks: [OverlaySketchMark]
    /// Next mark index (`m<n>`) a fresh mark receives. Never reused after erase.
    public internal(set) var nextMarkIndex: Int
    /// Next part index (`p<n>`) a fresh part receives. Never reused after erase.
    public internal(set) var nextPartIndex: Int

    public static let empty = OverlaySketchDocument(marks: [], nextMarkIndex: 0, nextPartIndex: 1)

    init(marks: [OverlaySketchMark], nextMarkIndex: Int, nextPartIndex: Int) {
        self.marks = marks
        self.nextMarkIndex = nextMarkIndex
        self.nextPartIndex = nextPartIndex
    }

    /// Part ids in document order (a part is a contiguous run of marks).
    public var partIDs: [String] {
        var seen = Set<String>()
        var ordered: [String] = []
        for mark in marks where seen.insert(mark.partID).inserted {
            ordered.append(mark.partID)
        }
        return ordered
    }

    public func markIDs(inPart partID: String) -> [String] {
        marks.filter { $0.partID == partID }.map(\.id)
    }

    public var totalPointCount: Int {
        marks.reduce(0) { $0 + $1.pointCount }
    }

    // MARK: Decoding (the one validator)

    /// Decodes an `overlay.sketch` `marks_v1` source (`str(1..32768)`).
    public static func decode(source: String) throws -> OverlaySketchDocument {
        let count = source.unicodeScalars.count
        guard count >= 1, count <= OverlaySketchLimits.maxSourceLength else {
            throw OverlayError.invalidArgument("marks_v1 source must be 1...\(OverlaySketchLimits.maxSourceLength) characters")
        }
        return try decode(wire: OverlayWireValue.parseJSON(source))
    }

    /// Decodes raw helper output bytes (bounded to `maxScriptOutputBytes`).
    public static func decode(data: Data) throws -> OverlaySketchDocument {
        guard !data.isEmpty, data.count <= OverlaySketchLimits.maxScriptOutputBytes else {
            throw OverlayError.resourceExhausted("sketch output must be 1...\(OverlaySketchLimits.maxScriptOutputBytes) bytes")
        }
        return try decode(wire: OverlayWireValue.parseJSON(data))
    }

    static func decode(wire: OverlayWireValue) throws -> OverlaySketchDocument {
        let root = try SketchWire.object(wire, "document")
        try SketchWire.closedKeys(root, required: ["v", "marks"], optional: [], what: "document")
        guard try SketchWire.int(root["v"], "document.v") == 1 else {
            throw OverlayError.invalidArgument("document.v must be 1")
        }
        let rawMarks = try SketchWire.array(root["marks"], "marks")
        guard rawMarks.count <= OverlaySketchLimits.maxMarks else {
            throw OverlayError.resourceExhausted("more than \(OverlaySketchLimits.maxMarks) marks")
        }

        var marks: [OverlaySketchMark] = []
        marks.reserveCapacity(rawMarks.count)
        var nextPart = 1
        var currentPart: String?
        var points = 0
        for (index, raw) in rawMarks.enumerated() {
            let what = "marks[\(index)]"
            let map = try SketchWire.object(raw, what)
            let kind = try SketchWire.string(map["k"], "\(what).k")
            guard let spec = SketchWire.kindFields[kind] else {
                throw OverlayError.invalidArgument("\(what).k is not a known mark kind")
            }
            try SketchWire.closedKeys(
                map,
                required: Set(["k"]).union(spec.required),
                optional: Set(["id", "part", "tone"]).union(spec.optional),
                what: what
            )
            let id = "m\(index)"
            if let rawID = map["id"] {
                guard try SketchWire.string(rawID, "\(what).id") == id else {
                    throw OverlayError.invalidArgument("\(what).id must be \"\(id)\"")
                }
            }
            let newPartID = "p\(nextPart)"
            let partID: String
            if let rawPart = map["part"] {
                let given = try SketchWire.string(rawPart, "\(what).part")
                if given == newPartID {
                    partID = newPartID
                    currentPart = newPartID
                    nextPart += 1
                } else if let currentPart, given == currentPart {
                    partID = currentPart
                } else {
                    throw OverlayError.invalidArgument("\(what).part must continue the current part or start \"\(newPartID)\"")
                }
            } else {
                partID = newPartID
                currentPart = newPartID
                nextPart += 1
            }
            var tone = OverlayToneToken.ink
            if let rawTone = map["tone"] {
                let name = try SketchWire.string(rawTone, "\(what).tone")
                guard let parsed = OverlayToneToken(rawValue: name) else {
                    throw OverlayError.invalidArgument("\(what).tone is not a closed overlay tone")
                }
                tone = parsed
            }
            let content = try SketchWire.content(kind: kind, map: map, what: what)
            let mark = OverlaySketchMark(id: id, partID: partID, tone: tone, content: content)
            try mark.validate()
            points += mark.pointCount
            guard points <= OverlaySketchLimits.maxTotalPoints else {
                throw OverlayError.resourceExhausted("more than \(OverlaySketchLimits.maxTotalPoints) points")
            }
            marks.append(mark)
        }
        return OverlaySketchDocument(marks: marks, nextMarkIndex: marks.count, nextPartIndex: nextPart)
    }

    // MARK: Canonical encoding

    /// Canonical JSON (fixed key order, no whitespace) — byte-identical to draw-engine.js `serialize`.
    /// For edited documents ids may skip numbers, so the result is a snapshot, not re-decodable input.
    public func canonicalJSON() -> String {
        var out = "{\"v\":1,\"marks\":["
        for (index, mark) in marks.enumerated() {
            if index > 0 { out += "," }
            out += SketchWire.canonical(mark)
        }
        out += "]}"
        return out
    }
}

// MARK: - Wire parsing helpers

private enum SketchWire {
    struct FieldSpec {
        let required: Set<String>
        let optional: Set<String>
    }

    static let kindFields: [String: FieldSpec] = [
        "stroke": FieldSpec(required: ["pts", "w", "taper", "smooth"], optional: []),
        "line": FieldSpec(required: ["pts", "w"], optional: []),
        "arrow": FieldSpec(required: ["pts", "w"], optional: []),
        "polygon": FieldSpec(required: ["pts", "w", "fill"], optional: []),
        "rect": FieldSpec(required: ["box", "w", "fill"], optional: []),
        "ellipse": FieldSpec(required: ["box", "w", "fill"], optional: []),
        "wash": FieldSpec(required: ["shape", "box", "alpha"], optional: []),
        "text": FieldSpec(required: ["at", "text", "size"], optional: []),
        "graph": FieldSpec(required: ["box", "style", "pts"], optional: ["title"]),
        "timeline": FieldSpec(required: ["box", "events"], optional: [])
    ]

    static func object(_ value: OverlayWireValue?, _ what: String) throws -> [String: OverlayWireValue] {
        guard case .map(let map)? = value else { throw OverlayError.invalidArgument("\(what) must be an object") }
        return map
    }

    static func array(_ value: OverlayWireValue?, _ what: String) throws -> [OverlayWireValue] {
        guard case .array(let items)? = value else { throw OverlayError.invalidArgument("\(what) must be an array") }
        return items
    }

    static func int(_ value: OverlayWireValue?, _ what: String) throws -> Int {
        guard case .int(let raw)? = value, let narrowed = Int(exactly: raw) else {
            throw OverlayError.invalidArgument("\(what) must be an integer (floats are not allowed)")
        }
        return narrowed
    }

    static func string(_ value: OverlayWireValue?, _ what: String) throws -> String {
        guard case .string(let s)? = value else { throw OverlayError.invalidArgument("\(what) must be a string") }
        return s
    }

    static func bool(_ value: OverlayWireValue?, _ what: String) throws -> Bool {
        guard case .bool(let b)? = value else { throw OverlayError.invalidArgument("\(what) must be a boolean") }
        return b
    }

    static func closedKeys(
        _ map: [String: OverlayWireValue],
        required: Set<String>,
        optional: Set<String>,
        what: String
    ) throws {
        for key in map.keys.sorted() where !required.contains(key) && !optional.contains(key) {
            throw OverlayError.invalidArgument("\(what) has unknown field \"\(key)\"")
        }
        for key in required.sorted() where map[key] == nil {
            throw OverlayError.invalidArgument("\(what) is missing \"\(key)\"")
        }
    }

    static func point(_ value: OverlayWireValue?, _ what: String) throws -> OverlaySketchPoint {
        let pair = try array(value, what)
        guard pair.count == 2 else { throw OverlayError.invalidArgument("\(what) must be [x,y]") }
        return OverlaySketchPoint(try int(pair[0], "\(what).x"), try int(pair[1], "\(what).y"))
    }

    static func points(_ value: OverlayWireValue?, _ what: String, max: Int) throws -> [OverlaySketchPoint] {
        let items = try array(value, what)
        guard items.count <= max else {
            throw OverlayError.invalidArgument("\(what) has more than \(max) points")
        }
        return try items.enumerated().map { try point($0.element, "\(what)[\($0.offset)]") }
    }

    static func box(_ value: OverlayWireValue?, _ what: String) throws -> OverlaySketchBox {
        let items = try array(value, what)
        guard items.count == 4 else { throw OverlayError.invalidArgument("\(what) must be [x,y,w,h]") }
        return OverlaySketchBox(
            x: try int(items[0], "\(what).x"),
            y: try int(items[1], "\(what).y"),
            w: try int(items[2], "\(what).w"),
            h: try int(items[3], "\(what).h")
        )
    }

    static func enumValue<E: RawRepresentable>(_ type: E.Type, _ value: OverlayWireValue?, _ what: String) throws -> E
    where E.RawValue == String {
        let raw = try string(value, what)
        guard let parsed = E(rawValue: raw) else {
            throw OverlayError.invalidArgument("\(what) has an unknown value")
        }
        return parsed
    }

    static func content(kind: String, map: [String: OverlayWireValue], what: String) throws -> OverlaySketchMark.Content {
        switch kind {
        case "stroke":
            return .stroke(
                points: try points(map["pts"], "\(what).pts", max: OverlaySketchLimits.maxStrokePoints),
                width: try int(map["w"], "\(what).w"),
                taper: try enumValue(OverlaySketchTaper.self, map["taper"], "\(what).taper"),
                smooth: try bool(map["smooth"], "\(what).smooth")
            )
        case "line":
            return .line(points: try points(map["pts"], "\(what).pts", max: 2), width: try int(map["w"], "\(what).w"))
        case "arrow":
            return .arrow(points: try points(map["pts"], "\(what).pts", max: 2), width: try int(map["w"], "\(what).w"))
        case "polygon":
            return .polygon(
                points: try points(map["pts"], "\(what).pts", max: OverlaySketchLimits.maxPolygonPoints),
                width: try int(map["w"], "\(what).w"),
                fill: try enumValue(OverlaySketchFill.self, map["fill"], "\(what).fill")
            )
        case "rect":
            return .rect(
                box: try box(map["box"], "\(what).box"),
                width: try int(map["w"], "\(what).w"),
                fill: try enumValue(OverlaySketchFill.self, map["fill"], "\(what).fill")
            )
        case "ellipse":
            return .ellipse(
                box: try box(map["box"], "\(what).box"),
                width: try int(map["w"], "\(what).w"),
                fill: try enumValue(OverlaySketchFill.self, map["fill"], "\(what).fill")
            )
        case "wash":
            return .wash(
                shape: try enumValue(OverlaySketchWashShape.self, map["shape"], "\(what).shape"),
                box: try box(map["box"], "\(what).box"),
                alpha: try int(map["alpha"], "\(what).alpha")
            )
        case "text":
            return .text(
                at: try point(map["at"], "\(what).at"),
                text: try string(map["text"], "\(what).text"),
                size: try int(map["size"], "\(what).size")
            )
        case "graph":
            var title: String?
            if let rawTitle = map["title"] { title = try string(rawTitle, "\(what).title") }
            return .graph(
                box: try box(map["box"], "\(what).box"),
                style: try enumValue(OverlaySketchGraphStyle.self, map["style"], "\(what).style"),
                points: try points(map["pts"], "\(what).pts", max: OverlaySketchLimits.maxGraphPoints),
                title: title
            )
        case "timeline":
            let rawEvents = try array(map["events"], "\(what).events")
            guard rawEvents.count <= OverlaySketchLimits.maxTimelineEvents else {
                throw OverlayError.invalidArgument("\(what).events has more than \(OverlaySketchLimits.maxTimelineEvents) events")
            }
            let events = try rawEvents.enumerated().map { entry -> OverlaySketchTimelineEvent in
                let eventWhat = "\(what).events[\(entry.offset)]"
                let eventMap = try object(entry.element, eventWhat)
                try closedKeys(eventMap, required: ["t", "label"], optional: [], what: eventWhat)
                return OverlaySketchTimelineEvent(
                    t: try int(eventMap["t"], "\(eventWhat).t"),
                    label: try string(eventMap["label"], "\(eventWhat).label")
                )
            }
            return .timeline(box: try box(map["box"], "\(what).box"), events: events)
        default:
            throw OverlayError.invalidArgument("\(what).k is not a known mark kind")
        }
    }

    // MARK: Canonical encoding

    static func jsonString(_ s: String) -> String {
        var out = "\""
        for scalar in s.unicodeScalars {
            switch scalar {
            case "\"": out += "\\\""
            case "\\": out += "\\\\"
            case "\n": out += "\\n"
            case "\r": out += "\\r"
            case "\t": out += "\\t"
            case "\u{08}": out += "\\b"
            case "\u{0C}": out += "\\f"
            default:
                if scalar.value < 0x20 {
                    let hex = String(scalar.value, radix: 16)
                    out += "\\u" + String(repeating: "0", count: 4 - hex.count) + hex
                } else {
                    out.unicodeScalars.append(scalar)
                }
            }
        }
        out += "\""
        return out
    }

    static func jsonPoint(_ p: OverlaySketchPoint) -> String { "[\(p.x),\(p.y)]" }
    static func jsonPoints(_ pts: [OverlaySketchPoint]) -> String { "[" + pts.map(jsonPoint).joined(separator: ",") + "]" }
    static func jsonBox(_ b: OverlaySketchBox) -> String { "[\(b.x),\(b.y),\(b.w),\(b.h)]" }

    static func canonical(_ mark: OverlaySketchMark) -> String {
        var out = "{\"id\":\(jsonString(mark.id)),\"part\":\(jsonString(mark.partID)),\"k\":\"\(mark.kindName)\",\"tone\":\"\(mark.tone.rawValue)\","
        switch mark.content {
        case .stroke(let pts, let w, let taper, let smooth):
            out += "\"pts\":\(jsonPoints(pts)),\"w\":\(w),\"taper\":\"\(taper.rawValue)\",\"smooth\":\(smooth)"
        case .line(let pts, let w), .arrow(let pts, let w):
            out += "\"pts\":\(jsonPoints(pts)),\"w\":\(w)"
        case .polygon(let pts, let w, let fill):
            out += "\"pts\":\(jsonPoints(pts)),\"w\":\(w),\"fill\":\"\(fill.rawValue)\""
        case .rect(let box, let w, let fill), .ellipse(let box, let w, let fill):
            out += "\"box\":\(jsonBox(box)),\"w\":\(w),\"fill\":\"\(fill.rawValue)\""
        case .wash(let shape, let box, let alpha):
            out += "\"shape\":\"\(shape.rawValue)\",\"box\":\(jsonBox(box)),\"alpha\":\(alpha)"
        case .text(let at, let text, let size):
            out += "\"at\":\(jsonPoint(at)),\"text\":\(jsonString(text)),\"size\":\(size)"
        case .graph(let box, let style, let pts, let title):
            out += "\"box\":\(jsonBox(box)),\"style\":\"\(style.rawValue)\",\"pts\":\(jsonPoints(pts))"
            if let title { out += ",\"title\":\(jsonString(title))" }
        case .timeline(let box, let events):
            let list = events.map { "{\"t\":\($0.t),\"label\":\(jsonString($0.label))}" }.joined(separator: ",")
            out += "\"box\":\(jsonBox(box)),\"events\":[\(list)]"
        }
        out += "}"
        return out
    }
}

// MARK: - Script output (helper reply) decoding

/// Failure reported by the helper's drawing runtime that has no `OverlayError` equivalent.
public enum OverlaySketchScriptFailure: Error, Equatable, Sendable {
    /// draw-native.js cooperative `deadline_exceeded` (the supervisor's SIGKILL watchdog is separate).
    case deadlineExceeded(String)
}

extension OverlaySketchDocument {
    /// Decodes what `__overlayRun` returned: a marks document, or `{"error":{"code","message"}}`.
    /// Applies the same strict validator as `marks_v1` sources.
    public static func decodeScriptOutput(_ data: Data) throws -> OverlaySketchDocument {
        guard !data.isEmpty, data.count <= OverlaySketchLimits.maxScriptOutputBytes else {
            throw OverlayError.resourceExhausted("sketch output must be 1...\(OverlaySketchLimits.maxScriptOutputBytes) bytes")
        }
        let wire = try OverlayWireValue.parseJSON(data)
        if case .map(let map) = wire, map["error"] != nil {
            try SketchWire.closedKeys(map, required: ["error"], optional: [], what: "script error")
            let error = try SketchWire.object(map["error"], "error")
            try SketchWire.closedKeys(error, required: ["code", "message"], optional: [], what: "error")
            let code = try SketchWire.string(error["code"], "error.code")
            let message = try SketchWire.string(error["message"], "error.message")
            switch code {
            case "resource_exhausted": throw OverlayError.resourceExhausted(message)
            case "deadline_exceeded": throw OverlaySketchScriptFailure.deadlineExceeded(message)
            case "invalid_argument": throw OverlayError.invalidArgument(message)
            default: throw OverlayError.invalidArgument("unknown script error code")
            }
        }
        return try decode(wire: wire)
    }

    public static func decodeScriptOutput(_ text: String) throws -> OverlaySketchDocument {
        try decodeScriptOutput(Data(text.utf8))
    }
}

// MARK: - Edits

/// `overlay.edit` ops. `reverse` is a native extension beyond the wire enum (the adapter must not
/// accept it from the wire unless the catalog adds it).
public enum OverlaySketchEditOp: String, CaseIterable, Equatable, Sendable {
    case recolor, move, scale, erase, reverse, redraw, add, highlight, undo
}

public enum OverlaySketchParamValue: Equatable, Sendable {
    case null
    case bool(Bool)
    case int(Int)
    case string(String)
}

/// Closed `OverlayParam {name: str(1..32), value}` entry.
public struct OverlaySketchParam: Equatable, Sendable {
    public var name: String
    public var value: OverlaySketchParamValue

    public init(_ name: String, _ value: OverlaySketchParamValue) {
        self.name = name
        self.value = value
    }

    public static func int(_ name: String, _ value: Int) -> OverlaySketchParam { .init(name, .int(value)) }
    public static func string(_ name: String, _ value: String) -> OverlaySketchParam { .init(name, .string(value)) }

    /// Parses a wire `params` array. Overlay edits are capped at 16; figure geometry admits 32.
    public static func parse(wire: OverlayWireValue, limit: Int = OverlaySketchLimits.maxEditParams) throws -> [OverlaySketchParam] {
        let items = try SketchWire.array(wire, "params")
        guard items.count <= limit else {
            throw OverlayError.invalidArgument("params has more than \(limit) entries")
        }
        return try items.enumerated().map { entry in
            let what = "params[\(entry.offset)]"
            let map = try SketchWire.object(entry.element, what)
            try SketchWire.closedKeys(map, required: ["name", "value"], optional: [], what: what)
            let name = try SketchWire.string(map["name"], "\(what).name")
            guard (1...32).contains(name.unicodeScalars.count) else {
                throw OverlayError.invalidArgument("\(what).name must be 1...32 characters")
            }
            let value: OverlaySketchParamValue
            switch map["value"] {
            case .null?: value = .null
            case .bool(let b)?: value = .bool(b)
            case .int(let raw)?:
                guard raw >= Int64(Int32.min), raw <= Int64(Int32.max) else {
                    throw OverlayError.invalidArgument("\(what).value must fit a 32-bit integer")
                }
                value = .int(Int(raw))
            case .uint(let raw)?:
                guard raw <= UInt64(Int32.max) else {
                    throw OverlayError.invalidArgument("\(what).value must fit a 32-bit integer")
                }
                value = .int(Int(raw))
            case .string(let s)?:
                guard s.unicodeScalars.count <= 256 else {
                    throw OverlayError.invalidArgument("\(what).value must be at most 256 characters")
                }
                value = .string(s)
            default:
                throw OverlayError.invalidArgument("\(what).value must be null, bool, int32 or string")
            }
            return OverlaySketchParam(name, value)
        }
    }
}

public struct OverlaySketchEdit: Equatable, Sendable {
    public var op: OverlaySketchEditOp
    public var targetPart: String?
    public var params: [OverlaySketchParam]
    /// Validated marks for `add` / `redraw` (decoded from helper output or `marks_v1`); nil otherwise.
    public var marks: OverlaySketchDocument?

    public init(
        op: OverlaySketchEditOp,
        targetPart: String? = nil,
        params: [OverlaySketchParam] = [],
        marks: OverlaySketchDocument? = nil
    ) {
        self.op = op
        self.targetPart = targetPart
        self.params = params
        self.marks = marks
    }
}

public struct OverlaySketchEditResult: Equatable, Sendable {
    /// All live part ids after the edit, document order.
    public let partIDs: [String]
    public let addedPartIDs: [String]
    public let removedPartIDs: [String]
    public let undoDepth: Int
    /// Seconds the surface needs to play the reverse-draw of an `erase` (0 for every other op,
    /// for an erase of a part that was never revealed, under Reduce Motion, or without a surface).
    public internal(set) var eraseDuration: TimeInterval = 0
}

public struct OverlaySketchReveal: Equatable, Sendable {
    public let partID: String
    public let markIDs: [String]
    /// Seconds the surface animates (0 under Reduce Motion or without a surface).
    public let duration: TimeInterval
}

