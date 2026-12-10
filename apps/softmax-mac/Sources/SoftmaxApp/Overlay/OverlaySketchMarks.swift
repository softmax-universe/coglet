import Foundation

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

