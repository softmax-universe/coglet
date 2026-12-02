import Foundation
#if canImport(CoreGraphics)
import CoreGraphics
#endif

// S3b native 2D sketch engine (`overlay.sketch`, `marks_v1` and the validated output of
// `script_v1`). No JavaScript runs in this file or in Softmax.app: the isolated
// `SoftmaxOverlayWorker` evaluates `Resources/Overlay/draw-engine.js` + `draw-native.js` and
// returns a closed marks document, which `OverlaySketchDocument.decode…` re-validates here
// with ONE strict validator (the helper is never trusted).
//
// Coordinate system: a 10000x10000 integer "milli" canvas, origin top-left, mapped onto the
// sketch bounds. Widths and text sizes are milli of the SHORTER canvas side. No floats on the wire.

// MARK: - Limits and closed vocabularies

public enum OverlaySketchLimits {
    public static let canvas: Int = 10_000
    public static let maxMarks: Int = 2_048
    public static let maxParts: Int = 2_048
    public static let maxTotalPoints: Int = 16_384
    public static let maxStrokePoints: Int = 256
    public static let maxPolygonPoints: Int = 64
    public static let maxGraphPoints: Int = 64
    public static let maxTimelineEvents: Int = 32
    public static let maxTextLength: Int = 128
    public static let maxTitleLength: Int = 64
    public static let maxEventLabelLength: Int = 64
    public static let maxSourceLength: Int = 32_768
    public static let maxScriptOutputBytes: Int = 1_048_576
    public static let maxData: Int = 1_000_000
    public static let maxUndoDepth: Int = 32
    public static let maxIDCounter: Int = 1_000_000
    public static let maxEditParams: Int = 16
}

public enum OverlaySketchTaper: String, CaseIterable, Equatable, Sendable {
    case none
    case start = "in"
    case end = "out"
    case both
}

public enum OverlaySketchFill: String, CaseIterable, Equatable, Sendable {
    case none
    case tint
    case solid
}

public enum OverlaySketchWashShape: String, CaseIterable, Equatable, Sendable {
    case rect
    case ellipse
}

public enum OverlaySketchGraphStyle: String, CaseIterable, Equatable, Sendable {
    case line
    case bar
    case scatter
}

public struct OverlaySketchPoint: Equatable, Sendable {
    public var x: Int
    public var y: Int

    public init(_ x: Int, _ y: Int) {
        self.x = x
        self.y = y
    }
}

public struct OverlaySketchBox: Equatable, Sendable {
    public var x: Int
    public var y: Int
    public var w: Int
    public var h: Int

    public init(x: Int, y: Int, w: Int, h: Int) {
        self.x = x
        self.y = y
        self.w = w
        self.h = h
    }
}

public struct OverlaySketchTimelineEvent: Equatable, Sendable {
    public var t: Int
    public var label: String

    public init(t: Int, label: String) {
        self.t = t
        self.label = label
    }
}

/// Inclusive integer extent used for edit math (unlike `OverlaySketchBox` it may be degenerate).
struct OverlaySketchExtent: Equatable, Sendable {
    var minX: Int
    var minY: Int
    var maxX: Int
    var maxY: Int

    var width: Int { maxX - minX }
    var height: Int { maxY - minY }

    func union(_ other: OverlaySketchExtent) -> OverlaySketchExtent {
        OverlaySketchExtent(
            minX: min(minX, other.minX),
            minY: min(minY, other.minY),
            maxX: max(maxX, other.maxX),
            maxY: max(maxY, other.maxY)
        )
    }
}

// MARK: - Marks

public struct OverlaySketchMark: Equatable, Sendable {
    public enum Content: Equatable, Sendable {
        case stroke(points: [OverlaySketchPoint], width: Int, taper: OverlaySketchTaper, smooth: Bool)
        case line(points: [OverlaySketchPoint], width: Int)
        case arrow(points: [OverlaySketchPoint], width: Int)
        case polygon(points: [OverlaySketchPoint], width: Int, fill: OverlaySketchFill)
        case rect(box: OverlaySketchBox, width: Int, fill: OverlaySketchFill)
        case ellipse(box: OverlaySketchBox, width: Int, fill: OverlaySketchFill)
        case wash(shape: OverlaySketchWashShape, box: OverlaySketchBox, alpha: Int)
        case text(at: OverlaySketchPoint, text: String, size: Int)
        case graph(box: OverlaySketchBox, style: OverlaySketchGraphStyle, points: [OverlaySketchPoint], title: String?)
        case timeline(box: OverlaySketchBox, events: [OverlaySketchTimelineEvent])
    }

    public var id: String
    public var partID: String
    public var tone: OverlayToneToken
    public var content: Content

    public init(id: String, partID: String, tone: OverlayToneToken, content: Content) {
        self.id = id
        self.partID = partID
        self.tone = tone
        self.content = content
    }

    public var kindName: String {
        switch content {
        case .stroke: return "stroke"
        case .line: return "line"
        case .arrow: return "arrow"
        case .polygon: return "polygon"
        case .rect: return "rect"
        case .ellipse: return "ellipse"
        case .wash: return "wash"
        case .text: return "text"
        case .graph: return "graph"
        case .timeline: return "timeline"
        }
    }

    /// Points charged against `OverlaySketchLimits.maxTotalPoints` (same accounting as draw-engine.js).
    public var pointCount: Int {
        switch content {
        case .stroke(let points, _, _, _), .line(let points, _), .arrow(let points, _), .polygon(let points, _, _):
            return points.count
        case .graph(_, _, let points, _):
            return points.count
        case .timeline(_, let events):
            return events.count
        case .text:
            return 1
        case .rect, .ellipse, .wash:
            return 0
        }
    }

    // MARK: Range validation (single source of truth for decode, edits and script output)

    func validate() throws {
        let canvas = OverlaySketchLimits.canvas
        func fail(_ message: String) -> OverlayError {
            OverlayError.invalidArgument("mark \(id): \(message)")
        }
        func checkPoint(_ p: OverlaySketchPoint, _ what: String) throws {
            guard (0...canvas).contains(p.x), (0...canvas).contains(p.y) else {
                throw fail("\(what) must be within 0...\(canvas)")
            }
        }
        func checkPoints(_ points: [OverlaySketchPoint], _ range: ClosedRange<Int>, _ what: String) throws {
            guard range.contains(points.count) else {
                throw fail("\(what) needs \(range.lowerBound)...\(range.upperBound) points")
            }
            for p in points { try checkPoint(p, what) }
        }
        func checkBox(_ b: OverlaySketchBox, _ what: String) throws {
            guard (0...canvas).contains(b.x), (0...canvas).contains(b.y),
                  (1...canvas).contains(b.w), (1...canvas).contains(b.h),
                  b.x + b.w <= canvas, b.y + b.h <= canvas else {
                throw fail("\(what) must be a non-empty box inside the canvas")
            }
        }
        func checkInt(_ v: Int, _ range: ClosedRange<Int>, _ what: String) throws {
            guard range.contains(v) else { throw fail("\(what) must be \(range.lowerBound)...\(range.upperBound)") }
        }
        func checkText(_ s: String, _ max: Int, _ what: String) throws {
            let count = s.unicodeScalars.count
            guard count >= 1, count <= max else { throw fail("\(what) must be 1...\(max) characters") }
            for scalar in s.unicodeScalars where scalar.value < 0x20 || scalar.value == 0x7F {
                throw fail("\(what) must not contain control characters")
            }
        }

        guard OverlaySketchMark.isValidID(id, prefix: "m"), OverlaySketchMark.isValidID(partID, prefix: "p") else {
            throw OverlayError.invalidArgument("mark \(id): malformed mark or part id")
        }
        switch content {
        case .stroke(let points, let width, _, _):
            try checkPoints(points, 2...OverlaySketchLimits.maxStrokePoints, "pts")
            try checkInt(width, 1...500, "w")
        case .line(let points, let width), .arrow(let points, let width):
            try checkPoints(points, 2...2, "pts")
            try checkInt(width, 1...500, "w")
        case .polygon(let points, let width, _):
            try checkPoints(points, 3...OverlaySketchLimits.maxPolygonPoints, "pts")
            try checkInt(width, 0...500, "w")
        case .rect(let box, let width, _), .ellipse(let box, let width, _):
            try checkBox(box, "box")
            try checkInt(width, 0...500, "w")
        case .wash(_, let box, let alpha):
            try checkBox(box, "box")
            try checkInt(alpha, 1...100, "alpha")
        case .text(let at, let text, let size):
            try checkPoint(at, "at")
            try checkText(text, OverlaySketchLimits.maxTextLength, "text")
            try checkInt(size, 50...2000, "size")
        case .graph(let box, _, let points, let title):
            try checkBox(box, "box")
            let data = OverlaySketchLimits.maxData
            guard (2...OverlaySketchLimits.maxGraphPoints).contains(points.count) else {
                throw fail("pts needs 2...\(OverlaySketchLimits.maxGraphPoints) points")
            }
            for p in points {
                guard (-data...data).contains(p.x), (-data...data).contains(p.y) else {
                    throw fail("graph data must be within -\(data)...\(data)")
                }
            }
            if let title { try checkText(title, OverlaySketchLimits.maxTitleLength, "title") }
        case .timeline(let box, let events):
            try checkBox(box, "box")
            guard (1...OverlaySketchLimits.maxTimelineEvents).contains(events.count) else {
                throw fail("events needs 1...\(OverlaySketchLimits.maxTimelineEvents) events")
            }
            for e in events {
                try checkInt(e.t, 0...canvas, "events.t")
                try checkText(e.label, OverlaySketchLimits.maxEventLabelLength, "events.label")
            }
        }
    }

    static func isValidID(_ id: String, prefix: Character) -> Bool {
        guard id.first == prefix else { return false }
        let digits = id.dropFirst()
        guard !digits.isEmpty, digits.count <= 9, digits.allSatisfy({ $0.isASCII && $0.isNumber }) else { return false }
        // Canonical: no leading zeros (except the literal "m0").
        return digits.count == 1 || digits.first != "0"
    }

    // MARK: Geometry used by edits

    /// Approximate text extent in canvas milli (0.55em per glyph, 1.2em line height), clamped to the canvas.
    static func approximateTextExtent(at: OverlaySketchPoint, text: String, size: Int) -> OverlaySketchExtent {
        let canvas = OverlaySketchLimits.canvas
        let width = max(1, min(canvas - at.x, text.unicodeScalars.count * size * 55 / 100))
        let height = max(1, min(canvas - at.y, size * 12 / 10))
        return OverlaySketchExtent(minX: at.x, minY: at.y, maxX: at.x + width, maxY: at.y + height)
    }

    var extent: OverlaySketchExtent {
        func ofPoints(_ points: [OverlaySketchPoint]) -> OverlaySketchExtent {
            var e = OverlaySketchExtent(
                minX: points.first?.x ?? 0, minY: points.first?.y ?? 0,
                maxX: points.first?.x ?? 0, maxY: points.first?.y ?? 0
            )
            for p in points {
                e.minX = min(e.minX, p.x)
                e.minY = min(e.minY, p.y)
                e.maxX = max(e.maxX, p.x)
                e.maxY = max(e.maxY, p.y)
            }
            return e
        }
        func ofBox(_ b: OverlaySketchBox) -> OverlaySketchExtent {
            OverlaySketchExtent(minX: b.x, minY: b.y, maxX: b.x + b.w, maxY: b.y + b.h)
        }
        switch content {
        case .stroke(let points, _, _, _), .line(let points, _), .arrow(let points, _), .polygon(let points, _, _):
            return ofPoints(points)
        case .rect(let box, _, _), .ellipse(let box, _, _), .wash(_, let box, _),
             .graph(let box, _, _, _), .timeline(let box, _):
            return ofBox(box)
        case .text(let at, let text, let size):
            return OverlaySketchMark.approximateTextExtent(at: at, text: text, size: size)
        }
    }

    /// Applies coordinate/length mappings. Graph data space and timeline `t` are never transformed.
    func transformed(
        point: (OverlaySketchPoint) -> OverlaySketchPoint,
        box: (OverlaySketchBox) -> OverlaySketchBox,
        length: (Int) -> Int
    ) -> OverlaySketchMark {
        var mark = self
        func strokeWidth(_ w: Int) -> Int { min(500, max(1, length(w))) }
        func outlineWidth(_ w: Int) -> Int { w == 0 ? 0 : min(500, max(1, length(w))) }
        switch content {
        case .stroke(let pts, let w, let taper, let smooth):
            mark.content = .stroke(points: pts.map(point), width: strokeWidth(w), taper: taper, smooth: smooth)
        case .line(let pts, let w):
            mark.content = .line(points: pts.map(point), width: strokeWidth(w))
        case .arrow(let pts, let w):
            mark.content = .arrow(points: pts.map(point), width: strokeWidth(w))
        case .polygon(let pts, let w, let fill):
            mark.content = .polygon(points: pts.map(point), width: outlineWidth(w), fill: fill)
        case .rect(let b, let w, let fill):
            mark.content = .rect(box: box(b), width: outlineWidth(w), fill: fill)
        case .ellipse(let b, let w, let fill):
            mark.content = .ellipse(box: box(b), width: outlineWidth(w), fill: fill)
        case .wash(let shape, let b, let alpha):
            mark.content = .wash(shape: shape, box: box(b), alpha: alpha)
        case .text(let at, let text, let size):
            mark.content = .text(at: point(at), text: text, size: min(2000, max(50, length(size))))
        case .graph(let b, let style, let pts, let title):
            mark.content = .graph(box: box(b), style: style, points: pts, title: title)
        case .timeline(let b, let events):
            mark.content = .timeline(box: box(b), events: events)
        }
        return mark
    }

    /// Reverses stroke/line/arrow/polygon point order; nil when the mark has no direction.
    func reversedDirection() -> OverlaySketchMark? {
        var mark = self
        switch content {
        case .stroke(let pts, let w, let taper, let smooth):
            mark.content = .stroke(points: Array(pts.reversed()), width: w, taper: taper, smooth: smooth)
        case .line(let pts, let w):
            mark.content = .line(points: Array(pts.reversed()), width: w)
        case .arrow(let pts, let w):
            mark.content = .arrow(points: Array(pts.reversed()), width: w)
        case .polygon(let pts, let w, let fill):
            mark.content = .polygon(points: Array(pts.reversed()), width: w, fill: fill)
        default:
            return nil
        }
        return mark
    }
}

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

// MARK: - Pure model (document + reveal state + bounded undo). Atomic by value semantics.

struct OverlaySketchModel: Equatable, Sendable {
    struct Snapshot: Equatable, Sendable {
        var document: OverlaySketchDocument
        var revealed: Set<String>
    }

    private(set) var document: OverlaySketchDocument = .empty
    private(set) var revealedParts: Set<String> = []
    private(set) var undoStack: [Snapshot] = []

    var undoDepth: Int { undoStack.count }

    mutating func replace(with newDocument: OverlaySketchDocument) {
        document = newDocument
        revealedParts = []
        undoStack = []
    }

    mutating func reset() {
        replace(with: .empty)
    }

    var firstUnrevealedPart: String? {
        document.partIDs.first { !revealedParts.contains($0) }
    }

    var isFullyRevealed: Bool { firstUnrevealedPart == nil }

    mutating func markRevealed(_ partID: String) {
        if document.partIDs.contains(partID) { revealedParts.insert(partID) }
    }

    /// Applies one edit all-or-nothing: on any throw `self` is unchanged.
    mutating func apply(_ edit: OverlaySketchEdit) throws -> OverlaySketchEditResult {
        var next = self
        let result = try next.applyUnchecked(edit)
        self = next
        return result
    }

    // MARK: Internals

    private struct Params {
        private var values: [String: OverlaySketchParamValue] = [:]

        init(_ params: [OverlaySketchParam], allowed: Set<String>) throws {
            guard params.count <= OverlaySketchLimits.maxEditParams else {
                throw OverlayError.invalidArgument("params has more than \(OverlaySketchLimits.maxEditParams) entries")
            }
            for param in params {
                guard allowed.contains(param.name) else {
                    throw OverlayError.invalidArgument("unknown param \"\(param.name)\" for this op")
                }
                guard values[param.name] == nil else {
                    throw OverlayError.invalidArgument("duplicate param \"\(param.name)\"")
                }
                values[param.name] = param.value
            }
        }

        func int(_ name: String, in range: ClosedRange<Int>) throws -> Int? {
            guard let value = values[name] else { return nil }
            guard case .int(let n) = value, range.contains(n) else {
                throw OverlayError.invalidArgument("param \"\(name)\" must be an integer \(range.lowerBound)...\(range.upperBound)")
            }
            return n
        }

        func tone(_ name: String) throws -> OverlayToneToken? {
            guard let value = values[name] else { return nil }
            guard case .string(let s) = value, let tone = OverlayToneToken(rawValue: s) else {
                throw OverlayError.invalidArgument("param \"\(name)\" must be a closed overlay tone")
            }
            return tone
        }
    }

    private mutating func applyUnchecked(_ edit: OverlaySketchEdit) throws -> OverlaySketchEditResult {
        let beforeParts = document.partIDs
        let before = Snapshot(document: document, revealed: revealedParts)

        if edit.op == .undo {
            _ = try Params(edit.params, allowed: [])
            guard edit.targetPart == nil, edit.marks == nil else {
                throw OverlayError.invalidArgument("undo takes no target or marks")
            }
            guard let snapshot = undoStack.popLast() else {
                throw OverlayError.notFound("nothing to undo")
            }
            document = snapshot.document
            revealedParts = snapshot.revealed
            return result(beforeParts: beforeParts)
        }

        if edit.marks != nil && edit.op != .add && edit.op != .redraw {
            throw OverlayError.invalidArgument("\(edit.op.rawValue) takes no marks")
        }
        let targetPart = try resolveTarget(edit.targetPart)

        switch edit.op {
        case .recolor:
            let params = try Params(edit.params, allowed: ["tone"])
            guard let tone = try params.tone("tone") else {
                throw OverlayError.invalidArgument("recolor needs a \"tone\" param")
            }
            try mutateTargets(part: targetPart) { $0.tone = tone }

        case .move:
            let params = try Params(edit.params, allowed: ["dx", "dy"])
            let dx = try params.int("dx", in: -10_000...10_000)
            let dy = try params.int("dy", in: -10_000...10_000)
            guard dx != nil || dy != nil else {
                throw OverlayError.invalidArgument("move needs \"dx\" and/or \"dy\"")
            }
            guard let extent = unionExtent(part: targetPart) else {
                throw OverlayError.notFound("nothing to move")
            }
            let canvas = OverlaySketchLimits.canvas
            // Clamp the delta so the moved marks stay on the canvas (shape is preserved).
            let moveX = max(-extent.minX, min(canvas - extent.maxX, dx ?? 0))
            let moveY = max(-extent.minY, min(canvas - extent.maxY, dy ?? 0))
            translate(part: targetPart, dx: moveX, dy: moveY)

        case .scale:
            let params = try Params(edit.params, allowed: ["factor_milli"])
            guard let factor = try params.int("factor_milli", in: 100...10_000) else {
                throw OverlayError.invalidArgument("scale needs a \"factor_milli\" param (1000 = 1x)")
            }
            try scale(part: targetPart, factor: factor)

        case .erase:
            _ = try Params(edit.params, allowed: [])
            guard let part = targetPart else {
                throw OverlayError.invalidArgument("erase needs a target_part")
            }
            document.marks.removeAll { $0.partID == part }
            revealedParts.remove(part)

        case .reverse:
            _ = try Params(edit.params, allowed: [])
            var changed = false
            for index in document.marks.indices where targetPart == nil || document.marks[index].partID == targetPart {
                if let reversed = document.marks[index].reversedDirection() {
                    document.marks[index] = reversed
                    changed = true
                }
            }
            guard changed else {
                throw OverlayError.invalidArgument("reverse found no stroke, line, arrow or polygon in the target")
            }

        case .redraw:
            _ = try Params(edit.params, allowed: [])
            if let replacement = edit.marks {
                guard let part = targetPart else {
                    throw OverlayError.invalidArgument("redraw with marks needs a target_part")
                }
                try replaceMarks(ofPart: part, with: replacement)
                revealedParts.remove(part)
            } else if let part = targetPart {
                revealedParts.remove(part)   // replay the reveal of one part
            } else {
                revealedParts = []           // replay the whole sketch
            }

        case .add:
            _ = try Params(edit.params, allowed: [])
            guard targetPart == nil else {
                throw OverlayError.invalidArgument("add takes no target_part")
            }
            guard let addition = edit.marks, !addition.marks.isEmpty else {
                throw OverlayError.invalidArgument("add needs marks")
            }
            try appendMarks(addition)

        case .highlight:
            let params = try Params(edit.params, allowed: ["tone", "padding"])
            guard let part = targetPart else {
                throw OverlayError.invalidArgument("highlight needs a target_part")
            }
            let tone = try params.tone("tone") ?? .amber
            let padding = try params.int("padding", in: 0...2_000) ?? 200
            try insertHighlight(behind: part, tone: tone, padding: padding)

        case .undo:
            break // handled above
        }

        try validateInvariants()
        undoStack.append(before)
        if undoStack.count > OverlaySketchLimits.maxUndoDepth {
            undoStack.removeFirst(undoStack.count - OverlaySketchLimits.maxUndoDepth)
        }
        return result(beforeParts: beforeParts)
    }

    private func result(beforeParts: [String]) -> OverlaySketchEditResult {
        let afterParts = document.partIDs
        let beforeSet = Set(beforeParts)
        let afterSet = Set(afterParts)
        return OverlaySketchEditResult(
            partIDs: afterParts,
            addedPartIDs: afterParts.filter { !beforeSet.contains($0) },
            removedPartIDs: beforeParts.filter { !afterSet.contains($0) },
            undoDepth: undoStack.count
        )
    }

    private func resolveTarget(_ target: String?) throws -> String? {
        guard let target else { return nil }
        guard OverlaySketchMark.isValidID(target, prefix: "p") else {
            throw OverlayError.invalidArgument("target_part must look like \"p1\"")
        }
        guard document.marks.contains(where: { $0.partID == target }) else {
            throw OverlayError.notFound("no part \(target)")
        }
        return target
    }

    private func isTargeted(_ mark: OverlaySketchMark, _ part: String?) -> Bool {
        part == nil || mark.partID == part
    }

    private mutating func mutateTargets(part: String?, _ body: (inout OverlaySketchMark) -> Void) throws {
        var any = false
        for index in document.marks.indices where isTargeted(document.marks[index], part) {
            body(&document.marks[index])
            any = true
        }
        guard any else { throw OverlayError.notFound("nothing to edit") }
    }

    private func unionExtent(part: String?) -> OverlaySketchExtent? {
        var result: OverlaySketchExtent?
        for mark in document.marks where isTargeted(mark, part) {
            result = result.map { $0.union(mark.extent) } ?? mark.extent
        }
        return result
    }

    private mutating func translate(part: String?, dx: Int, dy: Int) {
        for index in document.marks.indices where isTargeted(document.marks[index], part) {
            document.marks[index] = document.marks[index].transformed(
                point: { OverlaySketchPoint($0.x + dx, $0.y + dy) },
                box: { OverlaySketchBox(x: $0.x + dx, y: $0.y + dy, w: $0.w, h: $0.h) },
                length: { $0 }
            )
        }
    }

    /// Half away from zero integer division (`divisor > 0`).
    private static func roundedDivide(_ numerator: Int, _ divisor: Int) -> Int {
        let quotient = numerator / divisor
        let remainder = numerator % divisor
        if abs(remainder) * 2 >= divisor { return quotient + (numerator < 0 ? -1 : 1) }
        return quotient
    }

    private mutating func scale(part: String?, factor: Int) throws {
        guard let extent = unionExtent(part: part) else { throw OverlayError.notFound("nothing to scale") }
        let cx = (extent.minX + extent.maxX) / 2
        let cy = (extent.minY + extent.maxY) / 2
        func scaled(_ value: Int, about center: Int) -> Int {
            center + OverlaySketchModel.roundedDivide((value - center) * factor, 1_000)
        }
        let scaledMarks: [(Int, OverlaySketchMark)] = document.marks.indices.compactMap { index in
            guard isTargeted(document.marks[index], part) else { return nil }
            let mark = document.marks[index].transformed(
                point: { OverlaySketchPoint(scaled($0.x, about: cx), scaled($0.y, about: cy)) },
                box: {
                    OverlaySketchBox(
                        x: scaled($0.x, about: cx),
                        y: scaled($0.y, about: cy),
                        w: max(1, OverlaySketchModel.roundedDivide($0.w * factor, 1_000)),
                        h: max(1, OverlaySketchModel.roundedDivide($0.h * factor, 1_000))
                    )
                },
                length: { OverlaySketchModel.roundedDivide($0 * factor, 1_000) }
            )
            return (index, mark)
        }
        var scaledExtent: OverlaySketchExtent?
        for (_, mark) in scaledMarks {
            scaledExtent = scaledExtent.map { $0.union(mark.extent) } ?? mark.extent
        }
        guard let newExtent = scaledExtent else { throw OverlayError.notFound("nothing to scale") }
        let canvas = OverlaySketchLimits.canvas
        guard newExtent.width <= canvas, newExtent.height <= canvas else {
            throw OverlayError.invalidArgument("scale would exceed the canvas")
        }
        // Keep the scaled marks on the canvas by sliding them back in.
        let shiftX = newExtent.minX < 0 ? -newExtent.minX : (newExtent.maxX > canvas ? canvas - newExtent.maxX : 0)
        let shiftY = newExtent.minY < 0 ? -newExtent.minY : (newExtent.maxY > canvas ? canvas - newExtent.maxY : 0)
        for (index, mark) in scaledMarks {
            document.marks[index] = mark.transformed(
                point: { OverlaySketchPoint($0.x + shiftX, $0.y + shiftY) },
                box: { OverlaySketchBox(x: $0.x + shiftX, y: $0.y + shiftY, w: $0.w, h: $0.h) },
                length: { $0 }
            )
        }
    }

    private mutating func allocateMarkID() throws -> String {
        guard document.nextMarkIndex < OverlaySketchLimits.maxIDCounter else {
            throw OverlayError.resourceExhausted("sketch mark id space exhausted")
        }
        defer { document.nextMarkIndex += 1 }
        return "m\(document.nextMarkIndex)"
    }

    private mutating func allocatePartID() throws -> String {
        guard document.nextPartIndex < OverlaySketchLimits.maxIDCounter else {
            throw OverlayError.resourceExhausted("sketch part id space exhausted")
        }
        defer { document.nextPartIndex += 1 }
        return "p\(document.nextPartIndex)"
    }

    /// Re-ids helper/marks_v1 marks with this document's counters; `forcedPart` puts all in one part.
    private mutating func reIDed(_ addition: OverlaySketchDocument, forcedPart: String?) throws -> [OverlaySketchMark] {
        var partMap: [String: String] = [:]
        var out: [OverlaySketchMark] = []
        for mark in addition.marks {
            var copy = mark
            copy.id = try allocateMarkID()
            if let forcedPart {
                copy.partID = forcedPart
            } else if let mapped = partMap[mark.partID] {
                copy.partID = mapped
            } else {
                let fresh = try allocatePartID()
                partMap[mark.partID] = fresh
                copy.partID = fresh
            }
            out.append(copy)
        }
        return out
    }

    private mutating func appendMarks(_ addition: OverlaySketchDocument) throws {
        document.marks.append(contentsOf: try reIDed(addition, forcedPart: nil))
    }

    private mutating func replaceMarks(ofPart part: String, with replacement: OverlaySketchDocument) throws {
        guard !replacement.marks.isEmpty else {
            throw OverlayError.invalidArgument("redraw marks must not be empty")
        }
        guard let firstIndex = document.marks.firstIndex(where: { $0.partID == part }) else {
            throw OverlayError.notFound("no part \(part)")
        }
        let fresh = try reIDed(replacement, forcedPart: part)
        document.marks.removeAll { $0.partID == part }
        document.marks.insert(contentsOf: fresh, at: min(firstIndex, document.marks.count))
    }

    private mutating func insertHighlight(behind part: String, tone: OverlayToneToken, padding: Int) throws {
        guard let extent = unionExtent(part: part),
              let firstIndex = document.marks.firstIndex(where: { $0.partID == part }) else {
            throw OverlayError.notFound("no part \(part)")
        }
        let canvas = OverlaySketchLimits.canvas
        var x0 = max(0, extent.minX - padding)
        var y0 = max(0, extent.minY - padding)
        var x1 = min(canvas, extent.maxX + padding)
        var y1 = min(canvas, extent.maxY + padding)
        // A flat target (zero width/height, no padding) still gets a 1-milli-thick wash.
        if x1 <= x0 { x1 = min(canvas, x0 + 1); x0 = x1 - 1 }
        if y1 <= y0 { y1 = min(canvas, y0 + 1); y0 = y1 - 1 }
        let box = OverlaySketchBox(x: x0, y: y0, w: max(1, x1 - x0), h: max(1, y1 - y0))
        let mark = OverlaySketchMark(
            id: try allocateMarkID(),
            partID: try allocatePartID(),
            tone: tone,
            content: .wash(shape: .rect, box: box, alpha: 28)
        )
        document.marks.insert(mark, at: firstIndex)   // behind the target part
    }

    private func validateInvariants() throws {
        guard document.marks.count <= OverlaySketchLimits.maxMarks else {
            throw OverlayError.resourceExhausted("more than \(OverlaySketchLimits.maxMarks) marks")
        }
        guard document.partIDs.count <= OverlaySketchLimits.maxParts else {
            throw OverlayError.resourceExhausted("more than \(OverlaySketchLimits.maxParts) parts")
        }
        guard document.totalPointCount <= OverlaySketchLimits.maxTotalPoints else {
            throw OverlayError.resourceExhausted("more than \(OverlaySketchLimits.maxTotalPoints) points")
        }
        var seenMarkIDs = Set<String>()
        for mark in document.marks {
            guard seenMarkIDs.insert(mark.id).inserted else {
                throw OverlayError.invalidArgument("duplicate mark id \(mark.id)")
            }
            try mark.validate()
        }
    }
}

// MARK: - Pure geometry (canvas milli -> layer points, outlines)

public struct OverlaySketchGeometry: Equatable, Sendable {
    public var size: CGSize
    /// True when the hosting layer has a top-left origin (flipped `OverlayCanvasView`).
    public var isHostFlipped: Bool

    public init(size: CGSize, isHostFlipped: Bool = true) {
        self.size = size
        self.isHostFlipped = isHostFlipped
    }

    /// Points per canvas milli on the shorter side (widths and text sizes use this).
    public var unit: CGFloat { min(size.width, size.height) / CGFloat(OverlaySketchLimits.canvas) }

    /// Top-left-origin point for a milli coordinate.
    public func topLeft(xMilli: Double, yMilli: Double) -> CGPoint {
        CGPoint(
            x: CGFloat(xMilli) / CGFloat(OverlaySketchLimits.canvas) * size.width,
            y: CGFloat(yMilli) / CGFloat(OverlaySketchLimits.canvas) * size.height
        )
    }

    /// Layer-space point for a milli coordinate.
    public func point(xMilli: Double, yMilli: Double) -> CGPoint {
        let p = topLeft(xMilli: xMilli, yMilli: yMilli)
        return isHostFlipped ? p : CGPoint(x: p.x, y: size.height - p.y)
    }

    public func point(_ p: OverlaySketchPoint) -> CGPoint {
        point(xMilli: Double(p.x), yMilli: Double(p.y))
    }

    public func rect(_ box: OverlaySketchBox) -> CGRect {
        let a = topLeft(xMilli: Double(box.x), yMilli: Double(box.y))
        let b = topLeft(xMilli: Double(box.x + box.w), yMilli: Double(box.y + box.h))
        let width = b.x - a.x
        let height = b.y - a.y
        return isHostFlipped
            ? CGRect(x: a.x, y: a.y, width: width, height: height)
            : CGRect(x: a.x, y: size.height - b.y, width: width, height: height)
    }

    /// Layer-space frame for an item whose top-left corner sits at `topLeft` (top-left-origin points).
    public func frame(topLeft: CGPoint, size itemSize: CGSize) -> CGRect {
        isHostFlipped
            ? CGRect(x: topLeft.x, y: topLeft.y, width: itemSize.width, height: itemSize.height)
            : CGRect(x: topLeft.x, y: size.height - topLeft.y - itemSize.height, width: itemSize.width, height: itemSize.height)
    }

    /// Reveal time in seconds for a mark (stroke-length based; bounded).
    public func revealDuration(of mark: OverlaySketchMark) -> TimeInterval {
        switch mark.content {
        case .stroke(let pts, _, _, _), .line(let pts, _), .arrow(let pts, _), .polygon(let pts, _, _):
            let length = OverlaySketchOutline.length(of: pts.map { topLeft(xMilli: Double($0.x), yMilli: Double($0.y)) })
            return min(0.9, max(0.18, Double(length) / 900.0))
        case .rect, .ellipse: return 0.35
        case .wash: return 0.4
        case .text: return 0.3
        case .graph: return 0.8
        case .timeline: return 0.7
        }
    }
}

enum OverlaySketchOutline {
    static func length(of points: [CGPoint]) -> CGFloat {
        guard points.count > 1 else { return 0 }
        var total: CGFloat = 0
        for index in 1..<points.count {
            total += hypot(points[index].x - points[index - 1].x, points[index].y - points[index - 1].y)
        }
        return total
    }

    /// Samples a polyline (linear) or Catmull-Rom spline through `points`, `perSegment` samples per span.
    static func resample(_ points: [CGPoint], smooth: Bool, perSegment: Int) -> [CGPoint] {
        guard points.count >= 2, perSegment >= 1 else { return points }
        var out: [CGPoint] = []
        for i in 0..<(points.count - 1) {
            let p1 = points[i]
            let p2 = points[i + 1]
            let p0 = points[max(i - 1, 0)]
            let p3 = points[min(i + 2, points.count - 1)]
            for step in 0..<perSegment {
                let t = CGFloat(step) / CGFloat(perSegment)
                if smooth {
                    let t2 = t * t
                    let t3 = t2 * t
                    let x = 0.5 * ((2 * p1.x) + (-p0.x + p2.x) * t
                        + (2 * p0.x - 5 * p1.x + 4 * p2.x - p3.x) * t2
                        + (-p0.x + 3 * p1.x - 3 * p2.x + p3.x) * t3)
                    let y = 0.5 * ((2 * p1.y) + (-p0.y + p2.y) * t
                        + (2 * p0.y - 5 * p1.y + 4 * p2.y - p3.y) * t2
                        + (-p0.y + 3 * p1.y - 3 * p2.y + p3.y) * t3)
                    out.append(CGPoint(x: x, y: y))
                } else {
                    out.append(CGPoint(x: p1.x + (p2.x - p1.x) * t, y: p1.y + (p2.y - p1.y) * t))
                }
            }
        }
        out.append(points[points.count - 1])
        return out
    }

    /// Width profile in 0...1 along normalized arc position `t`.
    static func taperFactor(_ t: CGFloat, taper: OverlaySketchTaper) -> CGFloat {
        let ramp: CGFloat = 0.3
        let head = min(1, t / ramp)
        let tail = min(1, (1 - t) / ramp)
        switch taper {
        case .none: return 1
        case .start: return head
        case .end: return tail
        case .both: return min(head, tail)
        }
    }

    /// Closed outline polygon of a variable-width stroke around `centerline`.
    static func taperedPolygon(centerline: [CGPoint], halfWidth: CGFloat, taper: OverlaySketchTaper) -> [CGPoint] {
        guard centerline.count >= 2 else { return [] }
        var cumulative: [CGFloat] = [0]
        for i in 1..<centerline.count {
            cumulative.append(cumulative[i - 1] + hypot(centerline[i].x - centerline[i - 1].x, centerline[i].y - centerline[i - 1].y))
        }
        let total = cumulative[cumulative.count - 1]
        guard total > 0.0001 else {
            // Degenerate stroke: a small diamond dot.
            let c = centerline[0]
            return [
                CGPoint(x: c.x, y: c.y - halfWidth), CGPoint(x: c.x + halfWidth, y: c.y),
                CGPoint(x: c.x, y: c.y + halfWidth), CGPoint(x: c.x - halfWidth, y: c.y)
            ]
        }
        var left: [CGPoint] = []
        var right: [CGPoint] = []
        for i in 0..<centerline.count {
            let before = centerline[max(i - 1, 0)]
            let after = centerline[min(i + 1, centerline.count - 1)]
            var dx = after.x - before.x
            var dy = after.y - before.y
            let norm = hypot(dx, dy)
            if norm > 0.0001 { dx /= norm; dy /= norm } else { dx = 1; dy = 0 }
            let half = halfWidth * taperFactor(cumulative[i] / total, taper: taper)
            let nx = -dy * half
            let ny = dx * half
            left.append(CGPoint(x: centerline[i].x + nx, y: centerline[i].y + ny))
            right.append(CGPoint(x: centerline[i].x - nx, y: centerline[i].y - ny))
        }
        return left + right.reversed()
    }
}

// MARK: - Surface + runtime

/// Renders sketch state. `OverlaySketchLayerSurface` is the CALayer implementation; tests inject fakes.
@MainActor
public protocol OverlaySketchSurface: AnyObject {
    /// Reconciles the surface to `marks` (rebuilding changed marks) and shows exactly the revealed parts.
    func sync(marks: [OverlaySketchMark], revealedPartIDs: Set<String>)
    /// Shows `markIDs` (in order), animating the stroke/fade-in when `animated`. Returns seconds animated.
    func reveal(markIDs: [String], animated: Bool) -> TimeInterval
    /// Plays the reverse of `reveal` for `markIDs` (last mark first, each stroke un-drawing back to
    /// its start) and detaches them so the next `sync` does not resurrect them. Returns seconds animated.
    /// Called BEFORE the `sync` that reflects the erase; marks that are not visible are dropped instantly.
    func erase(markIDs: [String], animated: Bool) -> TimeInterval
    func removeAll()
}

extension OverlaySketchSurface {
    /// Surfaces without an erase animation just let the following `sync` drop the marks.
    public func erase(markIDs: [String], animated: Bool) -> TimeInterval { 0 }
}

/// Native 2D sketch engine: validated `marks_v1` data in, native CALayers out, live transactional edits.
///
/// Typical flow (adapter side): `load(marksV1:)` or `load(scriptOutput:)` -> `partIDs` is the
/// `overlay.sketch` result; pace with `revealNext()` (stroke boundaries), `pause()` / `resume()`;
/// `apply(_:)` for `overlay.edit`; `clear()` for `overlay.clear` / Escape.
@MainActor
public final class OverlaySketchRuntime {
    public let surface: (any OverlaySketchSurface)?
    public private(set) var isPaused: Bool = false
    private var model = OverlaySketchModel()

    public init(surface: (any OverlaySketchSurface)? = nil) {
        self.surface = surface
    }

    // MARK: State

    public var document: OverlaySketchDocument { model.document }
    public var marks: [OverlaySketchMark] { model.document.marks }
    public var partIDs: [String] { model.document.partIDs }
    public var partCount: Int { partIDs.count }
    public var markCount: Int { model.document.marks.count }
    public var revealedPartIDs: [String] { partIDs.filter { model.revealedParts.contains($0) } }
    public var isFullyRevealed: Bool { model.isFullyRevealed }
    public var undoDepth: Int { model.undoDepth }

    // MARK: Decoding

    /// Same validator for `marks_v1` sources and helper output.
    public static func decodeScriptOutput(_ data: Data) throws -> OverlaySketchDocument {
        try OverlaySketchDocument.decodeScriptOutput(data)
    }

    public static func decodeScriptOutput(_ text: String) throws -> OverlaySketchDocument {
        try OverlaySketchDocument.decodeScriptOutput(text)
    }

    // MARK: Load / clear

    /// Replaces the sketch from a `marks_v1` source. Nothing changes if validation throws.
    @discardableResult
    public func load(marksV1 source: String) throws -> [String] {
        load(document: try OverlaySketchDocument.decode(source: source))
    }

    /// Replaces the sketch from raw helper output (`__overlayRun` result). Nothing changes on throw.
    @discardableResult
    public func load(scriptOutput data: Data) throws -> [String] {
        load(document: try OverlaySketchDocument.decodeScriptOutput(data))
    }

    @discardableResult
    public func load(document: OverlaySketchDocument) -> [String] {
        model.replace(with: document)
        isPaused = false
        surface?.sync(marks: model.document.marks, revealedPartIDs: [])
        return model.document.partIDs
    }

    /// Removes every layer and resets ids, undo history and the paused flag (`overlay.clear`).
    public func clear() {
        model.reset()
        isPaused = false
        surface?.removeAll()
    }

    /// Re-syncs the surface (e.g. after the canvas was resized or Reduce Motion changed).
    public func refresh() {
        surface?.sync(marks: model.document.marks, revealedPartIDs: model.revealedParts)
    }

    // MARK: Reveal / pause

    /// Reveals the next unrevealed part at a stroke boundary. Nil when paused or fully revealed.
    @discardableResult
    public func revealNext() -> OverlaySketchReveal? {
        guard !isPaused, let part = model.firstUnrevealedPart else { return nil }
        return reveal(part: part)
    }

    /// Reveals every unrevealed part up to and including `partID`. Empty while paused.
    @discardableResult
    public func reveal(throughPart partID: String) throws -> [OverlaySketchReveal] {
        let ids = model.document.partIDs
        guard let target = ids.firstIndex(of: partID) else {
            throw OverlayError.notFound("no part \(partID)")
        }
        guard !isPaused else { return [] }
        return ids[...target].filter { !model.revealedParts.contains($0) }.map { reveal(part: $0) }
    }

    /// Reveals exactly the listed parts that are still hidden (document order), leaving every other
    /// hidden part hidden. Empty while paused. This is what per-part speech pacing drives.
    @discardableResult
    public func reveal(parts partIDs: [String]) -> [OverlaySketchReveal] {
        guard !isPaused else { return [] }
        let wanted = Set(partIDs)
        return model.document.partIDs
            .filter { wanted.contains($0) && !model.revealedParts.contains($0) }
            .map { reveal(part: $0) }
    }

    /// Parts that exist but are not revealed yet, document order.
    public var unrevealedPartIDs: [String] { partIDs.filter { !model.revealedParts.contains($0) } }

    /// Reveals everything that is still hidden. Empty while paused.
    @discardableResult
    public func revealAll() -> [OverlaySketchReveal] {
        guard !isPaused else { return [] }
        return model.document.partIDs.filter { !model.revealedParts.contains($0) }.map { reveal(part: $0) }
    }

    private func reveal(part: String) -> OverlaySketchReveal {
        let ids = model.document.markIDs(inPart: part)
        model.markRevealed(part)
        let duration = surface?.reveal(markIDs: ids, animated: true) ?? 0
        return OverlaySketchReveal(partID: part, markIDs: ids, duration: duration)
    }

    /// Holds drawing at the current stroke boundary; already-drawn marks stay. In-flight strokes finish.
    public func pause() { isPaused = true }

    public func resume() { isPaused = false }

    // MARK: Edits

    /// Applies one `overlay.edit` transactionally: on throw nothing (state, undo stack, layers) changed.
    /// A successful edit resumes a paused sketch. New parts from `add` / `highlight` start hidden —
    /// call `revealNext()` / `revealAll()`; `redraw` hides the target part again so it replays.
    /// `erase` of a visible part plays the reverse draw (`OverlaySketchEditResult.eraseDuration`).
    @discardableResult
    public func apply(_ edit: OverlaySketchEdit) throws -> OverlaySketchEditResult {
        let erasedMarkIDs: [String] = {
            guard edit.op == .erase, let part = edit.targetPart, model.revealedParts.contains(part) else { return [] }
            return model.document.markIDs(inPart: part)
        }()
        var result = try model.apply(edit)
        isPaused = false
        if !erasedMarkIDs.isEmpty {
            result.eraseDuration = surface?.erase(markIDs: erasedMarkIDs, animated: true) ?? 0
        }
        surface?.sync(marks: model.document.marks, revealedPartIDs: model.revealedParts)
        return result
    }

    @discardableResult
    public func undo() throws -> OverlaySketchEditResult {
        try apply(OverlaySketchEdit(op: .undo))
    }
}

// MARK: - CALayer surface (AppKit)

#if canImport(AppKit) && canImport(QuartzCore)
import AppKit
import QuartzCore

extension OverlaySketchRuntime {
    /// Runtime backed by a native `OverlaySketchLayerSurface` (add `rootLayer` under the canvas layer).
    public static func layerBacked(
        canvasSize: CGSize,
        isHostFlipped: Bool = true,
        reduceMotion: @escaping @MainActor () -> Bool = { NSWorkspace.shared.accessibilityDisplayShouldReduceMotion }
    ) -> OverlaySketchRuntime {
        OverlaySketchRuntime(surface: OverlaySketchLayerSurface(
            canvasSize: canvasSize,
            isHostFlipped: isHostFlipped,
            reduceMotion: reduceMotion
        ))
    }

    public var layerSurface: OverlaySketchLayerSurface? { surface as? OverlaySketchLayerSurface }
    public var rootLayer: CALayer? { layerSurface?.rootLayer }
}

/// Core Animation renderer: one container `CALayer` per mark, named with the mark id.
/// Strokes reveal by animating `strokeEnd`, tapered strokes through a stroke mask, fills/text by opacity.
/// Under Reduce Motion reveals are instant and tones use the high-contrast palette.
@MainActor
public final class OverlaySketchLayerSurface: OverlaySketchSurface {
    public let rootLayer: CALayer = {
        let layer = CALayer()
        layer.masksToBounds = false
        return layer
    }()

    public private(set) var geometry: OverlaySketchGeometry

    private struct Entry {
        let mark: OverlaySketchMark
        let reduceMotion: Bool
        let layer: CALayer
        let drawSeconds: TimeInterval
    }

    private var entries: [String: Entry] = [:]
    /// Layers playing their erase animation; removed lazily once `departingDeadline` has passed.
    private var departing: [CALayer] = []
    private var departingDeadline: CFTimeInterval = 0
    private let reduceMotionProvider: @MainActor () -> Bool
    private let contentsScale: CGFloat

    public init(
        canvasSize: CGSize,
        isHostFlipped: Bool = true,
        reduceMotion: @escaping @MainActor () -> Bool = { NSWorkspace.shared.accessibilityDisplayShouldReduceMotion }
    ) {
        self.geometry = OverlaySketchGeometry(size: canvasSize, isHostFlipped: isHostFlipped)
        self.reduceMotionProvider = reduceMotion
        self.contentsScale = NSScreen.main?.backingScaleFactor ?? 2
        rootLayer.frame = CGRect(origin: .zero, size: canvasSize)
    }

    /// Resizes the canvas; layers rebuild on the next `sync` (call `OverlaySketchRuntime.refresh()`).
    public func resize(to canvasSize: CGSize) {
        geometry.size = canvasSize
        rootLayer.frame = CGRect(origin: .zero, size: canvasSize)
        removeAll()
    }

    // MARK: OverlaySketchSurface

    public func sync(marks: [OverlaySketchMark], revealedPartIDs: Set<String>) {
        purgeDeparted()
        let reduceMotion = reduceMotionProvider()
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        let live = Set(marks.map(\.id))
        for (id, entry) in entries where !live.contains(id) {
            entry.layer.removeFromSuperlayer()
            entries[id] = nil
        }
        for (index, mark) in marks.enumerated() {
            let visible = revealedPartIDs.contains(mark.partID)
            let entry: Entry
            if let existing = entries[mark.id], existing.mark == mark, existing.reduceMotion == reduceMotion {
                entry = existing
            } else {
                entries[mark.id]?.layer.removeFromSuperlayer()
                let built = build(mark, reduceMotion: reduceMotion)
                rootLayer.addSublayer(built.layer)
                entry = Entry(mark: mark, reduceMotion: reduceMotion, layer: built.layer, drawSeconds: built.seconds)
                entries[mark.id] = entry
            }
            entry.layer.zPosition = CGFloat(index)
            if entry.layer.isHidden == visible {
                entry.layer.removeAllAnimations()
                entry.layer.sublayers?.forEach { $0.removeAllAnimations() }
                entry.layer.mask?.removeAllAnimations()
            }
            entry.layer.isHidden = !visible
        }
        CATransaction.commit()
    }

    public func reveal(markIDs: [String], animated: Bool) -> TimeInterval {
        var offset: TimeInterval = 0
        let reduceMotion = reduceMotionProvider()
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        for id in markIDs {
            guard let entry = entries[id] else { continue }
            entry.layer.isHidden = false
            guard animated, !reduceMotion, !entry.reduceMotion else { continue }
            animateReveal(entry, delay: offset)
            offset += entry.drawSeconds
        }
        CATransaction.commit()
        return offset
    }

    public func erase(markIDs: [String], animated: Bool) -> TimeInterval {
        purgeDeparted(force: false)
        let reduceMotion = reduceMotionProvider()
        var offset: TimeInterval = 0
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        for id in markIDs.reversed() {
            guard let entry = entries.removeValue(forKey: id) else { continue }
            guard animated, !reduceMotion, !entry.reduceMotion, !entry.layer.isHidden else {
                entry.layer.removeFromSuperlayer()
                continue
            }
            animateErase(entry, delay: offset)
            offset += entry.drawSeconds
            departing.append(entry.layer)
        }
        CATransaction.commit()
        if !departing.isEmpty { departingDeadline = max(departingDeadline, CACurrentMediaTime() + offset + 0.1) }
        return offset
    }

    public func removeAll() {
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        for entry in entries.values { entry.layer.removeFromSuperlayer() }
        entries = [:]
        purgeDeparted(force: true)
        CATransaction.commit()
    }

    /// Erased layers finish invisible (model values are already at the erased state); drop them from
    /// the tree once their animations are over, or immediately when `force`.
    private func purgeDeparted(force: Bool = false) {
        guard !departing.isEmpty, force || CACurrentMediaTime() >= departingDeadline else { return }
        for layer in departing { layer.removeFromSuperlayer() }
        departing = []
    }

    /// Names of mark layers still playing an erase animation (tests).
    public var departingLayerCount: Int { departing.count }

    // MARK: Introspection (tests)

    public var markLayerIDs: [String] { entries.keys.sorted() }

    public func markLayer(for markID: String) -> CALayer? { entries[markID]?.layer }

    // MARK: Animation

    private func animateReveal(_ entry: Entry, delay: TimeInterval) {
        let layer = entry.layer
        let duration = entry.drawSeconds
        func add(to target: CALayer, keyPath: String) {
            let animation = CABasicAnimation(keyPath: keyPath)
            animation.fromValue = 0.0
            animation.toValue = 1.0
            animation.duration = duration
            animation.beginTime = target.convertTime(CACurrentMediaTime(), from: nil) + delay
            animation.fillMode = .backwards
            animation.timingFunction = CAMediaTimingFunction(name: .easeInEaseOut)
            target.add(animation, forKey: "sketch.reveal")
        }
        if let mask = layer.mask {
            add(to: mask, keyPath: "strokeEnd")
        }
        for sub in layer.sublayers ?? [] {
            if sub.name == "stroke" {
                add(to: sub, keyPath: "strokeEnd")
            } else {
                add(to: sub, keyPath: "opacity")
            }
        }
    }

    /// Mirror of `animateReveal`: the model value jumps to the erased state, the animation plays
    /// 1 -> 0 (`.both` keeps the start value visible through the delay behind earlier erases).
    private func animateErase(_ entry: Entry, delay: TimeInterval) {
        let duration = entry.drawSeconds
        func add(to target: CALayer, keyPath: String) {
            let animation = CABasicAnimation(keyPath: keyPath)
            animation.fromValue = 1.0
            animation.toValue = 0.0
            animation.duration = duration
            animation.beginTime = target.convertTime(CACurrentMediaTime(), from: nil) + delay
            animation.fillMode = .both
            animation.timingFunction = CAMediaTimingFunction(name: .easeInEaseOut)
            target.add(animation, forKey: "sketch.erase")
        }
        if let mask = entry.layer.mask as? CAShapeLayer {
            mask.strokeEnd = 0
            add(to: mask, keyPath: "strokeEnd")
        }
        for sub in entry.layer.sublayers ?? [] {
            if sub.name == "stroke", let shape = sub as? CAShapeLayer {
                shape.strokeEnd = 0
                add(to: shape, keyPath: "strokeEnd")
            } else {
                sub.opacity = 0
                add(to: sub, keyPath: "opacity")
            }
        }
    }

    // MARK: Layer construction

    private func tint(_ tone: OverlayToneToken, reduceMotion: Bool, alpha: CGFloat = 1) -> CGColor {
        let base = (reduceMotion ? tone.highContrastColor : tone.color).cgColor
        return alpha >= 1 ? base : (base.copy(alpha: base.alpha * alpha) ?? base)
    }

    private func lineWidth(milli: Int, minimum: CGFloat = 1) -> CGFloat {
        max(minimum, CGFloat(milli) * geometry.unit)
    }

    private func shape(
        _ name: String,
        path: CGPath,
        stroke: CGColor? = nil,
        fill: CGColor? = nil,
        lineWidth: CGFloat = 0
    ) -> CAShapeLayer {
        let layer = CAShapeLayer()
        layer.name = name
        layer.frame = rootLayer.bounds
        layer.path = path
        layer.strokeColor = stroke
        layer.fillColor = fill
        layer.lineWidth = lineWidth
        layer.lineCap = .round
        layer.lineJoin = .round
        return layer
    }

    private func textLayer(
        _ string: String,
        fontPoints: CGFloat,
        color: CGColor,
        topLeft: CGPoint,
        maxWidth: CGFloat,
        centered: Bool = false
    ) -> CATextLayer {
        let font = NSFont.systemFont(ofSize: fontPoints, weight: .medium)
        let measured = NSString(string: string).size(withAttributes: [.font: font])
        let width = min(maxWidth, ceil(measured.width) + 2)
        let height = ceil(measured.height) + 2
        let origin = CGPoint(x: centered ? topLeft.x - width / 2 : topLeft.x, y: topLeft.y)
        let layer = CATextLayer()
        layer.name = "text"
        layer.string = string
        layer.font = font
        layer.fontSize = fontPoints
        layer.foregroundColor = color
        layer.alignmentMode = centered ? .center : .left
        layer.truncationMode = .end
        layer.isWrapped = false
        layer.contentsScale = contentsScale
        layer.frame = geometry.frame(topLeft: origin, size: CGSize(width: width, height: height))
        return layer
    }

    private func polylinePath(_ points: [CGPoint], close: Bool = false) -> CGMutablePath {
        let path = CGMutablePath()
        guard let first = points.first else { return path }
        path.move(to: first)
        for p in points.dropFirst() { path.addLine(to: p) }
        if close { path.closeSubpath() }
        return path
    }

    private func build(_ mark: OverlaySketchMark, reduceMotion: Bool) -> (layer: CALayer, seconds: TimeInterval) {
        let container = CALayer()
        container.name = mark.id
        container.frame = rootLayer.bounds
        container.isHidden = true
        let color = tint(mark.tone, reduceMotion: reduceMotion)
        let unit = geometry.unit

        func fillColor(_ fill: OverlaySketchFill) -> CGColor? {
            switch fill {
            case .none: return nil
            case .tint: return tint(mark.tone, reduceMotion: reduceMotion, alpha: 0.2)
            case .solid: return color
            }
        }

        switch mark.content {
        case .stroke(let pts, let width, let taper, let smooth):
            let layerPoints = pts.map { geometry.point($0) }
            if taper == .none {
                let sampled = smooth ? OverlaySketchOutline.resample(layerPoints, smooth: true, perSegment: 8) : layerPoints
                container.addSublayer(shape("stroke", path: polylinePath(sampled), stroke: color, lineWidth: lineWidth(milli: width)))
            } else {
                let centerline = OverlaySketchOutline.resample(layerPoints, smooth: smooth, perSegment: 8)
                let half = lineWidth(milli: width) / 2
                let outline = OverlaySketchOutline.taperedPolygon(centerline: centerline, halfWidth: half, taper: taper)
                container.addSublayer(shape("body", path: polylinePath(outline, close: true), fill: color))
                // Reveal along the centerline through a thick stroked mask.
                let mask = shape("mask", path: polylinePath(centerline), stroke: NSColor.black.cgColor, lineWidth: half * 2 + 4)
                container.mask = mask
            }

        case .line(let pts, let width):
            let a = geometry.point(pts[0])
            let b = geometry.point(pts[1])
            container.addSublayer(shape("stroke", path: polylinePath([a, b]), stroke: color, lineWidth: lineWidth(milli: width)))

        case .arrow(let pts, let width):
            let a = geometry.point(pts[0])
            let b = geometry.point(pts[1])
            let w = lineWidth(milli: width)
            let path = polylinePath([a, b])
            let angle = atan2(b.y - a.y, b.x - a.x)
            let head = max(12, w * 5)
            let spread = CGFloat.pi / 7
            for sign in [CGFloat(-1), CGFloat(1)] {
                path.move(to: b)
                path.addLine(to: CGPoint(
                    x: b.x - head * cos(angle + sign * spread),
                    y: b.y - head * sin(angle + sign * spread)
                ))
            }
            container.addSublayer(shape("stroke", path: path, stroke: color, lineWidth: w))

        case .polygon(let pts, let width, let fill):
            let path = polylinePath(pts.map { geometry.point($0) }, close: true)
            if let f = fillColor(fill) { container.addSublayer(shape("fill", path: path, fill: f)) }
            if width > 0 { container.addSublayer(shape("stroke", path: path, stroke: color, lineWidth: lineWidth(milli: width))) }

        case .rect(let box, let width, let fill), .ellipse(let box, let width, let fill):
            let rect = geometry.rect(box)
            let path = CGMutablePath()
            if case .ellipse = mark.content {
                path.addEllipse(in: rect)
            } else {
                path.addRect(rect)
            }
            if let f = fillColor(fill) { container.addSublayer(shape("fill", path: path, fill: f)) }
            if width > 0 { container.addSublayer(shape("stroke", path: path, stroke: color, lineWidth: lineWidth(milli: width))) }

        case .wash(let washShape, let box, let alpha):
            let rect = geometry.rect(box)
            let path = CGMutablePath()
            switch washShape {
            case .ellipse:
                path.addEllipse(in: rect)
            case .rect:
                let radius = min(rect.width, rect.height) * 0.12
                path.addRoundedRect(in: rect, cornerWidth: radius, cornerHeight: radius)
            }
            container.addSublayer(shape("fill", path: path, fill: tint(mark.tone, reduceMotion: reduceMotion, alpha: CGFloat(alpha) / 100)))

        case .text(let at, let text, let size):
            let topLeft = geometry.topLeft(xMilli: Double(at.x), yMilli: Double(at.y))
            let maxWidth = max(1, geometry.size.width - topLeft.x)
            container.addSublayer(textLayer(text, fontPoints: max(6, CGFloat(size) * unit), color: color, topLeft: topLeft, maxWidth: maxWidth))

        case .graph(let box, let style, let pts, let title):
            buildGraph(into: container, mark: mark, box: box, style: style, data: pts, title: title, reduceMotion: reduceMotion)

        case .timeline(let box, let events):
            buildTimeline(into: container, mark: mark, box: box, events: events, reduceMotion: reduceMotion)
        }

        return (container, geometry.revealDuration(of: mark))
    }

    private func buildGraph(
        into container: CALayer,
        mark: OverlaySketchMark,
        box: OverlaySketchBox,
        style: OverlaySketchGraphStyle,
        data: [OverlaySketchPoint],
        title: String?,
        reduceMotion: Bool
    ) {
        let color = tint(mark.tone, reduceMotion: reduceMotion)
        let axisColor = tint(.grey, reduceMotion: reduceMotion)
        let left = Double(box.x) + Double(box.w) * 0.10
        let right = Double(box.x + box.w) - Double(box.w) * 0.04
        let top = Double(box.y) + Double(box.h) * (title == nil ? 0.06 : 0.18)
        let bottom = Double(box.y + box.h) - Double(box.h) * 0.12

        var minX = Double(data.map(\.x).min() ?? 0)
        var maxX = Double(data.map(\.x).max() ?? 1)
        var minY = Double(data.map(\.y).min() ?? 0)
        var maxY = Double(data.map(\.y).max() ?? 1)
        if style == .bar { minY = min(minY, 0); maxY = max(maxY, 0) }
        if maxX <= minX { minX -= 1; maxX += 1 }
        if maxY <= minY { minY -= 1; maxY += 1 }
        func mapped(_ p: OverlaySketchPoint) -> CGPoint {
            let fx = (Double(p.x) - minX) / (maxX - minX)
            let fy = (Double(p.y) - minY) / (maxY - minY)
            return geometry.point(xMilli: left + fx * (right - left), yMilli: bottom - fy * (bottom - top))
        }

        let axes = polylinePath([
            geometry.point(xMilli: left, yMilli: top),
            geometry.point(xMilli: left, yMilli: bottom),
            geometry.point(xMilli: right, yMilli: bottom)
        ])
        container.addSublayer(shape("stroke", path: axes, stroke: axisColor, lineWidth: lineWidth(milli: 14)))

        switch style {
        case .line:
            container.addSublayer(shape("stroke", path: polylinePath(data.map(mapped)), stroke: color, lineWidth: lineWidth(milli: 30)))
        case .scatter:
            let path = CGMutablePath()
            let radius = max(2, 38 * geometry.unit)
            for p in data.map(mapped) {
                path.addEllipse(in: CGRect(x: p.x - radius, y: p.y - radius, width: radius * 2, height: radius * 2))
            }
            container.addSublayer(shape("fill", path: path, fill: color))
        case .bar:
            let path = CGMutablePath()
            let baseline = mapped(OverlaySketchPoint(0, 0)).y
            let barWidth = max(2, CGFloat((right - left) / Double(data.count)) * geometry.size.width / CGFloat(OverlaySketchLimits.canvas) * 0.6)
            for p in data.map(mapped) {
                let y0 = min(p.y, baseline)
                path.addRect(CGRect(x: p.x - barWidth / 2, y: y0, width: barWidth, height: abs(baseline - p.y)))
            }
            container.addSublayer(shape("fill", path: path, fill: color.copy(alpha: 0.85) ?? color))
        }

        if let title {
            let topLeft = geometry.topLeft(xMilli: Double(box.x), yMilli: Double(box.y))
            container.addSublayer(textLayer(
                title,
                fontPoints: max(6, 190 * geometry.unit),
                color: tint(.ink, reduceMotion: reduceMotion),
                topLeft: topLeft,
                maxWidth: max(1, CGFloat(box.w) * geometry.size.width / CGFloat(OverlaySketchLimits.canvas))
            ))
        }
    }

    private func buildTimeline(
        into container: CALayer,
        mark: OverlaySketchMark,
        box: OverlaySketchBox,
        events: [OverlaySketchTimelineEvent],
        reduceMotion: Bool
    ) {
        let color = tint(mark.tone, reduceMotion: reduceMotion)
        let ink = tint(.ink, reduceMotion: reduceMotion)
        let cy = Double(box.y) + Double(box.h) / 2
        let tick = Double(box.h) * 0.16
        let path = polylinePath([
            geometry.point(xMilli: Double(box.x), yMilli: cy),
            geometry.point(xMilli: Double(box.x + box.w), yMilli: cy)
        ])
        for event in events {
            let x = Double(box.x) + Double(event.t) / Double(OverlaySketchLimits.canvas) * Double(box.w)
            path.move(to: geometry.point(xMilli: x, yMilli: cy - tick))
            path.addLine(to: geometry.point(xMilli: x, yMilli: cy + tick))
        }
        container.addSublayer(shape("stroke", path: path, stroke: color, lineWidth: lineWidth(milli: 30)))

        let fontMilli = min(180.0, Double(box.h) * 0.24)
        let fontPoints = max(6, CGFloat(fontMilli) * geometry.unit)
        for (index, event) in events.enumerated() {
            let x = Double(box.x) + Double(event.t) / Double(OverlaySketchLimits.canvas) * Double(box.w)
            let above = index % 2 == 0
            let anchorY = above ? cy - tick - fontMilli * 1.3 : cy + tick
            let topLeft = geometry.topLeft(xMilli: x, yMilli: anchorY)
            container.addSublayer(textLayer(event.label, fontPoints: fontPoints, color: ink, topLeft: topLeft, maxWidth: geometry.size.width, centered: true))
        }
    }
}
#endif
